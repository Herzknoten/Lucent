//! Syncthing's folders without its web page (Richard, 2026-12-10: « replaces the syncthing website … i need to manually
//! pause and restart that specific folder for a deck sync when im editing a deck on powerpoint »; « maybe also make it
//! so that i can add folders remove organize as well »).
//!
//! Everything goes through the local REST API (never config.xml, which is only read for the GUI port and API key).
//! The key is read at run time, kept in memory, sent as X-API-Key to 127.0.0.1 only, re-read on a 401/403, and never
//! stored, logged or handed to the page. syncfit's own folders (`fit-*`, `rec-dev-*`) are never changed: the backend
//! refuses, whatever the page asks.
//!
//! « Sync my edits » (opt-in per folder, build 86; it replaced 83's auto-pause): see the section of that name below.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use reqwest::{Client, Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};

use crate::storage::db::Db;

type R<T> = Result<T, String>;

// The page compares these three texts (lib/health.ts).
pub const NOT_RUNNING: &str = "Syncthing isn't running";
pub const STARTING: &str = "Syncthing is starting";
pub const NOT_ANSWERING: &str = "Syncthing is running but not answering";
/// Syncthing.exe needed 2 min 42 s before it answered after a restart (XPS, 2026-12-22); older than this it is stuck.
const START_LIMIT: Duration = Duration::from_secs(10 * 60);
/// Its sign-in task had started it 1 min 56 s after boot that day.
const SIGN_IN_LIMIT: Duration = Duration::from_secs(3 * 60);
const AUTO_KEY: &str = "syncthing_autopause";
const HELD_KEY: &str = "syncthing_lucent_paused";
/// The last lock file must stay gone this long (PowerPoint's save renames settle) before Herzbar resumes.
const SETTLE: Duration = Duration::from_secs(5);
const EVENTS: &str = "FolderSummary,FolderPaused,FolderResumed,ConfigSaved,StateChanged,FolderCompletion,FolderErrors,FolderScanProgress";
const OFFICE: [&str; 9] = ["pptx", "ppt", "pptm", "xlsx", "xls", "xlsm", "docx", "doc", "docm"];

static CLIENT: Lazy<Client> = Lazy::new(|| client(Duration::from_secs(10)));
static LONG: Lazy<Client> = Lazy::new(|| client(Duration::from_secs(80)));
static API: Lazy<Mutex<Option<Api>>> = Lazy::new(|| Mutex::new(None));
/// Folders under auto-pause with their paths, for the watcher; KICK ends its wait when they changed.
static WATCH: Lazy<Mutex<Vec<(String, PathBuf, String)>>> = Lazy::new(|| Mutex::new(Vec::new()));
static KICK: (Mutex<bool>, parking_lot::Condvar) = (Mutex::new(false), parking_lot::Condvar::new());
static EVENTS_STARTED: AtomicBool = AtomicBool::new(false);
/// Syncthing changed its configuration: the watcher re-reads folder paths before reopening.
static REFRESH: AtomicBool = AtomicBool::new(false);
/// One pause/resume transition at a time, panel and watcher alike: a read of « paused », the change and the
/// ownership record happen together (Codex review 2026-12-10, F3).
static TRANSITION: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));
/// At most this many folders under auto-pause (WaitForMultipleObjects takes 64 handles).
const MAX_WATCHED: usize = 64;

fn client(timeout: Duration) -> Client {
    // Loopback only: no system proxy, and Syncthing's own self-signed certificate when its GUI uses HTTPS.
    // Never follow a redirect: the key header would go with it (reqwest keeps custom headers across hosts).
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .tls_danger_accept_invalid_certs(true)
        .build()
        .expect("static Syncthing client")
}

#[derive(Clone)]
struct Api {
    base: String,
    key: String,
}

/// syncfit's folders: never paused, edited or removed from Herzbar.
pub fn owned_by_syncfit(id: &str) -> bool {
    id.starts_with("fit-") || id.starts_with("rec-dev-")
}

/// syncfit's folders shown read-only (the two Richard opens); the others are not listed at all.
fn shown_locked(id: &str) -> bool {
    matches!(id, "rec-dev-outbox" | "rec-dev-phone")
}

/// Pure: `<gui>`'s address and API key from config.xml, as a loopback base URL and the key.
pub fn parse_gui(xml: &str) -> Option<(String, String)> {
    let start = xml.find("<gui")?;
    let end = xml[start..].find("</gui>")? + start;
    let gui = &xml[start..end];
    let attrs = &gui[..gui.find('>')?];
    let tls = attrs.contains("tls=\"true\"");
    let tag = |name: &str| -> Option<String> {
        let open = format!("<{name}>");
        let a = gui.find(&open)? + open.len();
        let b = gui[a..].find(&format!("</{name}>"))? + a;
        Some(gui[a..b].trim().to_string())
    };
    let key = tag("apikey").filter(|k| !k.is_empty() && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'))?;
    let address = tag("address").unwrap_or_else(|| "127.0.0.1:8384".into());
    let port = address.rsplit(':').next().and_then(|p| p.trim_end_matches('/').parse::<u16>().ok()).unwrap_or(8384);
    // Whatever address the GUI listens on, Herzbar talks to this PC only: the key never leaves it.
    Some((format!("{}://127.0.0.1:{port}", if tls { "https" } else { "http" }), key))
}

fn config_xml() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(local).join("Syncthing").join("config.xml")).filter(|p| p.is_file())
}

fn api(reload: bool) -> R<Api> {
    let mut slot = API.lock();
    if reload || slot.is_none() {
        *slot = config_xml().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|x| parse_gui(&x)).map(|(base, key)| Api { base, key });
    }
    slot.clone().ok_or_else(|| "Syncthing's settings were not found on this PC".into())
}

async fn call_with(client: &Client, method: Method, path: &str, body: Option<&Value>) -> R<Value> {
    for attempt in 0..2 {
        let api = api(attempt > 0)?;
        let mut req = client.request(method.clone(), format!("{}{}", api.base, path)).header("X-API-Key", &api.key);
        if let Some(b) = body {
            req = req.json(b);
        }
        let Ok(res) = req.send().await else { return Err(why_silent(process_age(), since_sign_in()).into()) };
        let status = res.status();
        if status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED {
            if attempt == 0 {
                continue; // the key may have changed: read it again once
            }
            return Err("Syncthing refused Herzbar's key".into());
        }
        if status.is_redirection() {
            return Err(format!("Syncthing answered {status}"));
        }
        let text = res.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            // Its own message (« folder path missing »…), never the key, should one ever be echoed back.
            let why: String = text.replace(&api.key, "…").trim().chars().take(200).collect();
            return Err(if why.is_empty() { format!("Syncthing answered {status}") } else { format!("Syncthing: {why}") });
        }
        return Ok(serde_json::from_str(&text).unwrap_or(Value::Null));
    }
    Err("Syncthing refused Herzbar's key".into())
}

/// Pure: what a silent Syncthing means (Richard, 2026-12-22: the bar said it wasn't running for minutes after each
/// restart, while it was starting). `process`: the age of its oldest process (None: no process; Some(None): not known).
pub fn why_silent(process: Option<Option<Duration>>, signed_in: Duration) -> &'static str {
    match process {
        Some(Some(age)) if age < START_LIMIT => STARTING,
        Some(_) => NOT_ANSWERING,
        None if signed_in < SIGN_IN_LIMIT => STARTING,
        None => NOT_RUNNING,
    }
}

fn since_filetime(ticks: i64) -> Duration {
    // 100 ns ticks since 1601-01-01.
    let ms = chrono::Utc::now().timestamp_millis() - (ticks / 10_000 - 11_644_473_600_000);
    Duration::from_millis(ms.max(0) as u64)
}

/// The age of the oldest syncthing.exe (it runs as a monitor and a worker; only the worker is ever restarted).
fn process_age() -> Option<Option<Duration>> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let mut found: Option<Option<Duration>> = None;
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            if super::from_wide(&e.szExeFile).eq_ignore_ascii_case("syncthing.exe") {
                let mut age = None;
                if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                    let (mut created, mut a, mut b, mut c) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
                    if GetProcessTimes(h, &mut created, &mut a, &mut b, &mut c).is_ok() {
                        age = Some(since_filetime(((created.dwHighDateTime as i64) << 32) | created.dwLowDateTime as i64));
                    }
                    let _ = CloseHandle(h);
                }
                found = Some(found.flatten().max(age));
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    found
}

/// How long ago he signed in (the time since boot when Windows does not say).
fn since_sign_in() -> Duration {
    use windows::Win32::System::RemoteDesktop::{WTS_CURRENT_SESSION, WTSFreeMemory, WTSINFOW, WTSQuerySessionInformationW, WTSSessionInfo};
    let mut buf = windows::core::PWSTR::null();
    let mut len = 0u32;
    let mut logon = 0i64;
    unsafe {
        if WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfo, &mut buf, &mut len).is_ok() && !buf.is_null() {
            if len as usize >= std::mem::size_of::<WTSINFOW>() {
                logon = std::ptr::read_unaligned(buf.0 as *const WTSINFOW).LogonTime;
            }
            WTSFreeMemory(buf.0 as *mut _);
        }
        if logon > 0 { since_filetime(logon) } else { Duration::from_millis(windows::Win32::System::SystemInformation::GetTickCount64()) }
    }
}

async fn call(method: Method, path: &str, body: Option<&Value>) -> R<Value> {
    call_with(&CLIENT, method, path, body).await
}

fn enc(id: &str) -> String {
    id.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// The panel's view
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    /// Builds 83 to 85 only (auto-pause, since replaced by « Sync my edits »): read once to resume what they paused.
    /// The lock file's document name (without « ~$ »).
    pub file: String,
    /// Resumed by hand while the document was still open: Herzbar leaves it alone until the lock goes.
    #[serde(default)]
    pub overridden: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub label: String,
    pub path: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub paused: bool,
    pub locked: bool,
    pub state: String,
    pub completion: Option<f64>,
    pub need_items: u64,
    pub errors: u64,
    pub last_scan: Option<String>,
    pub last_file: Option<String>,
    pub last_file_at: Option<String>,
    pub devices: Vec<String>,
    /// « Sync my edits » is on (stored under the auto-pause key of builds 83 to 85, so his opt-ins carry over).
    pub auto_pause: bool,
    /// The document Herzbar follows here right now, if any.
    pub edit: Option<Edit>,
    /// Syncthing's first file error here (« path: message »), with errors > 0.
    pub error_text: Option<String>,
    /// Every listed error is a file another app holds open (a document open in Word): it syncs when closed.
    pub errors_open_elsewhere: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    pub connected: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub folders: Vec<Folder>,
    pub devices: Vec<Device>,
    /// How long Syncthing has been up: its devices take a few minutes to connect after a start.
    pub uptime_s: Option<u64>,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn real_time(v: Option<&Value>) -> Option<String> {
    // Syncthing reports « never » as the zero time.
    v.and_then(Value::as_str).filter(|t| !t.starts_with("0001-") && !t.starts_with("1970-")).map(String::from)
}

/// Pure: one folder's row from its config, db/status (none while paused) and stats/folder entries.
pub fn folder_row(cfg: &Value, status: Option<&Value>, stats: Option<&Value>, my_id: &str, auto: bool) -> Folder {
    let id = s(cfg, "id");
    let paused = cfg.get("paused").and_then(Value::as_bool).unwrap_or(false);
    let num = |k: &str| status.and_then(|v| v.get(k)).and_then(Value::as_u64).unwrap_or(0);
    let state = if paused { "paused".to_string() } else { status.map(|v| s(v, "state")).filter(|t| !t.is_empty()).unwrap_or_else(|| "unknown".into()) };
    let global = num("globalBytes");
    let completion = status.map(|_| if global == 0 { 100.0 } else { (num("inSyncBytes") as f64 / global as f64 * 100.0).clamp(0.0, 100.0) });
    let devices = cfg
        .get("devices")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|d| s(d, "deviceID")).filter(|d| !d.is_empty() && d != my_id).collect())
        .unwrap_or_default();
    let label = s(cfg, "label");
    Folder {
        label: if label.is_empty() { id.clone() } else { label },
        path: s(cfg, "path"),
        kind: s(cfg, "type"),
        paused,
        locked: owned_by_syncfit(&id),
        state,
        completion,
        need_items: num("needTotalItems"),
        errors: num("errors") + num("pullErrors"),
        last_scan: real_time(stats.and_then(|v| v.get("lastScan"))),
        last_file: stats.and_then(|v| v.pointer("/lastFile/filename")).and_then(Value::as_str).filter(|f| !f.is_empty()).map(String::from),
        last_file_at: real_time(stats.and_then(|v| v.pointer("/lastFile/at"))),
        devices,
        auto_pause: auto && !owned_by_syncfit(&id),
        edit: None,
        error_text: None,
        errors_open_elsewhere: false,
        id,
    }
}

fn autos(db: &Db) -> Vec<String> {
    db.kv_get(AUTO_KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn helds(db: &Db) -> BTreeMap<String, Held> {
    db.kv_get(HELD_KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_helds(db: &Db, map: &BTreeMap<String, Held>) -> R<()> {
    db.kv_set(HELD_KEY, &serde_json::to_string(map).unwrap_or_default()).map_err(|e| e.to_string())
}


/// The paths of the folders with this label (labels need not be unique), as Explorer takes them.
pub async fn paths_of(label: &str) -> R<Vec<PathBuf>> {
    let cfg = call(Method::GET, "/rest/config/folders", None).await?;
    Ok(cfg.as_array().into_iter().flatten().filter(|f| s(f, "label") == label || s(f, "id") == label).map(|f| expand(&s(f, "path").replace('/', "\\"))).collect())
}

/// Asked once more after a moment: one request that failed among others that worked is no news.
async fn call_twice(path: &str) -> R<Value> {
    match call(Method::GET, path, None).await {
        Ok(v) => Ok(v),
        Err(_) => {
            tokio::time::sleep(Duration::from_secs(1)).await;
            call(Method::GET, path, None).await
        }
    }
}

pub async fn overview(app: &AppHandle) -> R<Overview> {
    start_events(app.clone());
    let cfg = call(Method::GET, "/rest/config/folders", None).await?;
    let devices = call(Method::GET, "/rest/config/devices", None).await?;
    // Neither may fail quietly: without them every device reads as not connected, this PC among them.
    let system = call_twice("/rest/system/status").await?;
    let my_id = s(&system, "myID");
    let connections = call_twice("/rest/system/connections").await?;
    let stats = call(Method::GET, "/rest/stats/folder", None).await.unwrap_or(Value::Null);
    let db = &app.state::<crate::AppState>().db;
    let auto = autos(db);
    let edits = edits();
    let mut folders = Vec::new();
    {
        let mut p = PROGRESS.lock();
        for f in cfg.as_array().into_iter().flatten() {
            let label = s(f, "label");
            p.labels.insert(s(f, "id"), label);
        }
    }
    for f in cfg.as_array().into_iter().flatten() {
        let id = s(f, "id");
        if owned_by_syncfit(&id) && !shown_locked(&id) {
            continue;
        }
        let paused = f.get("paused").and_then(Value::as_bool).unwrap_or(false);
        let status = if paused { None } else { call(Method::GET, &format!("/rest/db/status?folder={}", enc(&id)), None).await.ok() };
        let mut row = folder_row(f, status.as_ref(), stats.get(&id), &my_id, auto.contains(&id));
        row.edit = edits.iter().find(|e| e.id == id).cloned();
        if row.errors > 0 {
            if let Ok(v) = call(Method::GET, &format!("/rest/folder/errors?folder={}", enc(&id)), None).await {
                row.error_text = first_error(&v);
                row.errors_open_elsewhere = all_open_elsewhere(&v);
            }
        }
        folders.push(row);
    }
    let devices = devices
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| s(d, "deviceID"))
        .filter(|d| !d.is_empty() && *d != my_id)
        .map(|id| {
            let cfg = devices.as_array().and_then(|a| a.iter().find(|d| s(d, "deviceID") == id)).cloned().unwrap_or_default();
            let name = s(&cfg, "name");
            Device {
                connected: connections.pointer(&format!("/connections/{id}/connected")).and_then(Value::as_bool).unwrap_or(false),
                name: if name.is_empty() { id.chars().take(7).collect() } else { name },
                id,
            }
        })
        .collect();
    refresh_watch(app, &folders);
    Ok(Overview { folders, devices, uptime_s: system.get("uptime").and_then(Value::as_u64) })
}

/// Pure: /rest/folder/errors lists something, and all of it is « being used by another process ».
pub fn all_open_elsewhere(v: &Value) -> bool {
    let Some(list) = v.get("errors").and_then(Value::as_array) else { return false };
    !list.is_empty() && list.iter().all(|e| s(e, "error").to_lowercase().contains("being used by another process"))
}

/// Pure: « path: message » of the first entry of /rest/folder/errors.
pub fn first_error(v: &Value) -> Option<String> {
    let e = v.get("errors")?.as_array()?.first()?;
    let (path, msg) = (s(e, "path"), s(e, "error"));
    if msg.is_empty() {
        return None;
    }
    Some(if path.is_empty() { msg } else { format!("{path}: {msg}") })
}

/// Pure: a folder id Herzbar may put in a request path: one segment of plain characters (no separators or dot
/// segments a router could resolve to another folder's route).
pub fn plain_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id != "." && id != ".." && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn editable(id: &str) -> R<()> {
    if !plain_id(id) {
        Err("Herzbar only changes folders with a plain id".into())
    } else if owned_by_syncfit(id) {
        Err("This folder belongs to syncfit: Herzbar never changes it".into())
    } else {
        Ok(())
    }
}

async fn set_paused_raw(id: &str, paused: bool) -> R<()> {
    call(Method::PATCH, &format!("/rest/config/folders/{}", enc(id)), Some(&json!({ "paused": paused }))).await?;
    if !paused {
        // Pick the last edit up now, not at the next periodic scan.
        let _ = call(Method::POST, &format!("/rest/db/scan?folder={}", enc(id)), None).await;
    }
    Ok(())
}

/// Pause or Resume pressed in the panel.
pub async fn set_paused(app: &AppHandle, id: &str, paused: bool) -> R<()> {
    editable(id)?;
    let _turn = TRANSITION.lock().await;
    set_paused_raw(id, paused).await?;
    // Whatever he does by hand is his: a leftover auto-pause record from builds 83 to 85 is dropped.
    let db = &app.state::<crate::AppState>().db;
    let mut held = helds(db);
    if held.remove(id).is_some() {
        save_helds(db, &held)?;
    }
    Ok(())
}

pub async fn rescan(id: &str) -> R<()> {
    editable(id)?;
    call(Method::POST, &format!("/rest/db/scan?folder={}", enc(id)), None).await.map(|_| ())
}

pub async fn set_auto_pause(app: &AppHandle, id: &str, on: bool) -> R<()> {
    editable(id)?;
    let db = &app.state::<crate::AppState>().db;
    {
        let _turn = TRANSITION.lock().await;
        let mut list = autos(db);
        list.retain(|x| x != id);
        if on {
            list.push(id.to_string());
        }
        db.kv_set(AUTO_KEY, &serde_json::to_string(&list).unwrap_or_default()).map_err(|e| e.to_string())?;
    }
    overview(app).await.map(|_| ())
}

pub const KINDS: [&str; 3] = ["sendonly", "sendreceive", "receiveonly"];

/// Pure: a new folder id from its label (« NCLH Pitch Comp » → « nclh-pitch-comp-x7k2q »).
pub fn new_id(label: &str, suffix: &str) -> String {
    let mut slug = String::new();
    for c in label.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_end_matches('-').chars().take(32).collect();
    let id = format!("{}-{suffix}", slug.trim_end_matches('-'));
    // « fit » + suffix would read as syncfit's « fit-… »: such ids are prefixed.
    if slug.is_empty() || owned_by_syncfit(&id) { format!("folder-{}", id.trim_start_matches('-')) } else { id }
}

fn suffix() -> String {
    const ABC: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(7) as u64 ^ (std::process::id() as u64) << 32;
    (0..5)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ABC[(seed % ABC.len() as u64) as usize] as char
        })
        .collect()
}

/// Pure: the folder's device list for Syncthing, keeping the entries it already had (their other fields) and this PC.
pub fn device_entries(existing: &[Value], wanted: &[String], my_id: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in std::iter::once(my_id.to_string()).chain(wanted.iter().cloned()) {
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        out.push(existing.iter().find(|d| s(d, "deviceID") == id).cloned().unwrap_or_else(|| json!({ "deviceID": id })));
    }
    out
}

pub async fn add_folder(app: &AppHandle, label: &str, path: &str, kind: &str, devices: &[String]) -> R<String> {
    let label = label.trim();
    if label.is_empty() {
        return Err("Give the folder a name".into());
    }
    if !KINDS.contains(&kind) {
        return Err("Unknown folder type".into());
    }
    if !Path::new(path).is_dir() {
        return Err("That folder does not exist".into());
    }
    let current = call(Method::GET, "/rest/config/folders", None).await?;
    let norm = |p: &str| p.trim_end_matches(['\\', '/']).to_lowercase();
    if let Some(f) = current.as_array().into_iter().flatten().find(|f| norm(&s(f, "path")) == norm(path)) {
        return Err(format!("Already synced as « {} »", s(f, "label")));
    }
    let my_id = call(Method::GET, "/rest/system/status", None).await.map(|v| s(&v, "myID"))?;
    let mut folder = call(Method::GET, "/rest/config/defaults/folder", None).await?;
    if !folder.is_object() {
        folder = json!({});
    }
    let taken: Vec<String> = current.as_array().into_iter().flatten().map(|f| s(f, "id")).collect();
    let id = (0..8).map(|_| new_id(label, &suffix())).find(|id| !taken.contains(id)).ok_or("Could not find a free folder id")?;
    folder["id"] = json!(id);
    folder["label"] = json!(label);
    folder["path"] = json!(path);
    folder["type"] = json!(kind);
    folder["paused"] = json!(false);
    folder["devices"] = json!(device_entries(&[], devices, &my_id));
    call(Method::POST, "/rest/config/folders", Some(&folder)).await?;
    let _ = overview(app).await;
    Ok(id)
}

/// « Stop syncing »: removes the folder from Syncthing only; the files on disk stay.
pub async fn remove_folder(app: &AppHandle, id: &str) -> R<()> {
    editable(id)?;
    let _turn = TRANSITION.lock().await;
    call(Method::DELETE, &format!("/rest/config/folders/{}", enc(id)), None).await?;
    let db = &app.state::<crate::AppState>().db;
    let mut list = autos(db);
    list.retain(|x| x != id);
    let _ = db.kv_set(AUTO_KEY, &serde_json::to_string(&list).unwrap_or_default());
    let _ = overview(app).await;
    Ok(())
}

pub async fn edit_folder(id: &str, label: Option<String>, kind: Option<String>, devices: Option<Vec<String>>) -> R<()> {
    editable(id)?;
    let path = format!("/rest/config/folders/{}", enc(id));
    let mut patch = serde_json::Map::new();
    if let Some(l) = label.map(|l| l.trim().to_string()).filter(|l| !l.is_empty()) {
        patch.insert("label".into(), json!(l));
    }
    if let Some(k) = kind {
        if !KINDS.contains(&k.as_str()) {
            return Err("Unknown folder type".into());
        }
        patch.insert("type".into(), json!(k));
    }
    if let Some(wanted) = devices {
        let current = call(Method::GET, &path, None).await?;
        let my_id = call(Method::GET, "/rest/system/status", None).await.map(|v| s(&v, "myID"))?;
        let existing = current.get("devices").and_then(Value::as_array).cloned().unwrap_or_default();
        patch.insert("devices".into(), json!(device_entries(&existing, &wanted, &my_id)));
    }
    if patch.is_empty() {
        return Ok(());
    }
    call(Method::PATCH, &path, Some(&Value::Object(patch))).await.map(|_| ())
}

// ---------------------------------------------------------------------------------------------
// Live updates: Syncthing's event long-poll (started when the panel first asks)
// ---------------------------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------------
// Sync progress for the Now slot (Richard, 2026-12-13), from the same event stream: no extra requests
// ---------------------------------------------------------------------------------------------

/// An upload whose remote completion has not moved for this long is not « in progress » (an offline device).
const UPLOAD_STALE: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProgress {
    /// The folder's label, or "3 folders".
    pub label: String,
    /// Whole percent, the average of the folders (each folder at its slowest side).
    pub pct: f64,
    pub count: usize,
}

#[derive(Debug, Default)]
pub struct Progress {
    /// Folders pulling here (state « syncing »), with their local completion once a summary arrived.
    local: HashMap<String, Option<f64>>,
    /// (folder, device) → the device's completion of our data and when it last changed: uploads.
    remote: HashMap<(String, String), (f64, Instant)>,
    labels: HashMap<String, String>,
    last: Option<SyncProgress>,
}

static PROGRESS: Lazy<Mutex<Progress>> = Lazy::new(|| Mutex::new(Progress::default()));

fn num(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}

impl Progress {
    pub fn note(&mut self, e: &Value, now: Instant) {
        let Some(data) = e.get("data") else { return };
        let folder = s(data, "folder");
        if folder.is_empty() || owned_by_syncfit(&folder) {
            return;
        }
        match e.get("type").and_then(Value::as_str).unwrap_or("") {
            "StateChanged" => {
                if s(data, "to") == "syncing" {
                    self.local.entry(folder).or_insert(None);
                } else {
                    self.local.remove(&folder);
                }
            }
            "FolderSummary" => {
                if let (Some(sum), Some(slot)) = (data.get("summary"), self.local.get_mut(&folder)) {
                    let global = num(sum, "globalBytes");
                    *slot = Some(if global <= 0.0 { 100.0 } else { (num(sum, "inSyncBytes") / global * 100.0).clamp(0.0, 100.0) });
                }
            }
            "FolderCompletion" => {
                let key = (folder, s(data, "device"));
                let completion = num(data, "completion");
                if completion < 100.0 && num(data, "needBytes") > 0.0 {
                    let moved = self.remote.get(&key).is_none_or(|(c, _)| (*c - completion).abs() > f64::EPSILON);
                    let since = if moved { now } else { self.remote[&key].1 };
                    self.remote.insert(key, (completion, since));
                } else {
                    self.remote.remove(&key);
                }
            }
            "FolderPaused" => {
                self.local.remove(&folder);
                self.remote.retain(|(f, _), _| *f != folder);
            }
            _ => {}
        }
    }

    pub fn summary(&self, now: Instant) -> Option<SyncProgress> {
        // Each folder at its slowest side.
        let mut per: BTreeMap<&str, f64> = BTreeMap::new();
        let live = self.remote.iter().filter(|(_, (_, at))| now.duration_since(*at) < UPLOAD_STALE).map(|((f, _), (pct, _))| (f.as_str(), *pct));
        for (f, pct) in self.local.iter().map(|(f, p)| (f.as_str(), p.unwrap_or(0.0))).chain(live) {
            let e = per.entry(f).or_insert(100.0);
            *e = e.min(pct);
        }
        if per.is_empty() {
            return None;
        }
        let count = per.len();
        let pct = (per.values().sum::<f64>() / count as f64).round();
        let label = if count == 1 {
            let id = *per.keys().next().unwrap();
            self.labels.get(id).filter(|l| !l.is_empty()).cloned().unwrap_or_else(|| id.to_string())
        } else {
            format!("{count} folders")
        };
        Some(SyncProgress { label, pct, count })
    }
}

/// Feeds one batch of events, emits `syncthing:progress` when the summary changed.
fn progress_update(app: &AppHandle, events: &[Value], now: Instant) {
    let changed = {
        let mut p = PROGRESS.lock();
        for e in events {
            p.note(e, now);
        }
        let next = p.summary(now);
        if next == p.last {
            None
        } else {
            p.last = next.clone();
            Some(next)
        }
    };
    if let Some(next) = changed {
        let _ = app.emit("syncthing:progress", &next);
    }
}

fn start_events(app: AppHandle) {
    if EVENTS_STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let mut since: u64 = 0;
        let mut primed = false;
        loop {
            if !primed {
                // Start from the newest event: nothing old is replayed.
                match call_with(&CLIENT, Method::GET, &format!("/rest/events?limit=1&timeout=0&events={EVENTS}"), None).await {
                    Ok(v) => {
                        since = v.as_array().and_then(|a| a.last()).and_then(|e| e.get("id")).and_then(Value::as_u64).unwrap_or(0);
                        primed = true;
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        continue;
                    }
                }
            }
            match call_with(&LONG, Method::GET, &format!("/rest/events?since={since}&timeout=60&events={EVENTS}"), None).await {
                Ok(v) => {
                    let list = v.as_array().cloned().unwrap_or_default();
                    if let Some(last) = list.last().and_then(|e| e.get("id")).and_then(Value::as_u64) {
                        // Syncthing restarted: its ids start over.
                        if last < since {
                            primed = false;
                        }
                        since = last;
                    }
                    // Every answer, an empty one too (the 60 s timeout): uploads that went quiet expire.
                    progress_update(&app, &list, Instant::now());
                    if !list.is_empty() {
                        if list.iter().any(|e| e.get("type").and_then(Value::as_str) == Some("ConfigSaved")) {
                            REFRESH.store(true, Ordering::Relaxed);
                        }
                        let _ = app.emit("syncthing:changed", ());
                        tokio::time::sleep(Duration::from_millis(1500)).await; // a burst becomes one refresh
                    }
                }
                Err(_) => {
                    primed = false;
                    let _ = app.emit("syncthing:changed", ());
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Sync my edits: rescan a document the moment its edit lands on disk
// ---------------------------------------------------------------------------------------------
//
// Richard, 2026-12-10: « its not that i need it held whil ei edit, previously, it does not update while i was working
// on the deck in syncthing ». Decks open from OneDrive by their SharePoint URL (AutoSave): edits go to SharePoint and
// OneDrive writes them into the local file later (now and then, or on close), in place, which Syncthing's watcher
// can miss until its hourly scan. His pause/resume in the GUI was a forced rescan. So, per opted-in folder, Herzbar
// follows each open Office document (PowerPoint, Excel, Word through COM, mapped to the local path; a « ~$ » lock
// file as the fallback for plain folders) and, once the local file has changed and stayed put for 5 s, asks
// Syncthing to rescan just that file. After the document closes it looks again at 1, 2 and 5 minutes, then stops.
// Nothing is paused.

/// Pure: an Office owner lock file (« ~$Deck.pptx »), as the document name it stands for.
pub fn office_lock(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("~$")?;
    let ext = Path::new(rest).extension()?.to_str()?.to_ascii_lowercase();
    OFFICE.contains(&ext.as_str()).then_some(rest)
}

/// What a look through a folder's tree found.
#[derive(Debug, Clone, PartialEq)]
pub enum Scan {
    /// Documents with a lock file beside them, relative to the root with « / » separators.
    Locks(Vec<String>),
    /// A directory could not be read, or the tree is too big: not proof that the document was closed (F6).
    Incomplete,
}

/// Office lock files in the folder's tree (Syncthing's own .stfolder / .stversions skipped, at most 50 000 entries).
pub fn find_locks(root: &Path) -> Scan {
    let mut stack = vec![(root.to_path_buf(), String::new())];
    let mut seen = 0usize;
    let mut found = Vec::new();
    while let Some((dir, rel)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else { return Scan::Incomplete };
        for e in read {
            let Ok(e) = e else { return Scan::Incomplete };
            seen += 1;
            if seen > 50_000 {
                return Scan::Incomplete;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else { return Scan::Incomplete };
            let child = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if kind.is_dir() {
                if name != ".stfolder" && name != ".stversions" {
                    stack.push((e.path(), child));
                }
            } else if let Some(doc) = office_lock(&name) {
                found.push(if rel.is_empty() { doc.to_string() } else { format!("{rel}/{doc}") });
            }
        }
    }
    found.sort();
    Scan::Locks(found)
}

/// A file's size and modification time (ms): what « the edit landed » is read from. Metadata only: never opens or
/// downloads a OneDrive placeholder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sig {
    pub mtime: u128,
    pub size: u64,
}

fn sig_of(path: &Path) -> Option<Sig> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
    Some(Sig { mtime, size: m.len() })
}

/// After a close: look again this long after it, then stop.
pub const RETRIES: [Duration; 3] = [Duration::from_secs(60), Duration::from_secs(120), Duration::from_secs(300)];

/// One open (or just closed) document Herzbar follows.
#[derive(Debug, Clone)]
pub struct Track {
    pub id: String,
    pub label: String,
    /// Relative to the folder root, « / » separators (Syncthing's « sub »).
    pub rel: String,
    pub path: PathBuf,
    pub open: bool,
    /// What the file was when first seen, or at the last rescan Herzbar asked for.
    pub base: Option<Sig>,
    /// A newer state and when it was first seen; once it holds for SETTLE, Herzbar rescans.
    pub seen: Option<(Sig, Instant)>,
    pub closed_at: Option<Instant>,
    /// Timed looks after the close already done.
    pub retries: usize,
    /// An edit landed and was rescanned after the close: nothing more to wait for.
    pub landed: bool,
}

impl Track {
    pub fn new(id: &str, label: &str, rel: &str, path: PathBuf, base: Option<Sig>) -> Self {
        Track { id: id.into(), label: label.into(), rel: rel.into(), path, open: true, base, seen: None, closed_at: None, retries: 0, landed: false }
    }
    pub fn file(&self) -> &str {
        self.rel.rsplit('/').next().unwrap_or(&self.rel)
    }
    /// Open again, or closed (the clock for the timed looks starts).
    pub fn set_open(&mut self, open: bool, now: Instant) {
        if open && !self.open {
            (self.closed_at, self.retries, self.landed) = (None, 0, false);
        } else if !open && self.open {
            self.closed_at = Some(now);
        }
        self.open = open;
    }
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Nothing,
    /// The edit landed: rescan the file (with a toast).
    Scan,
    /// A timed look after the close: rescan quietly.
    Retry,
    /// Done with this document.
    Drop,
}

/// Pure: one document's turn, given its file's state now.
pub fn step(t: &mut Track, sig: Option<Sig>, now: Instant) -> Step {
    if let Some(sig) = sig {
        if t.base.is_none() && t.seen.is_none() && t.open && t.closed_at.is_none() {
            t.base = Some(sig); // first sight: nothing new yet
        } else if Some(sig) != t.base {
            match t.seen {
                Some((s, at)) if s == sig => {
                    if now.duration_since(at) >= SETTLE {
                        (t.base, t.seen) = (Some(sig), None);
                        if t.closed_at.is_some() {
                            t.landed = true;
                        }
                        return Step::Scan;
                    }
                }
                _ => t.seen = Some((sig, now)), // still being written: wait until it holds still
            }
            return Step::Nothing;
        } else {
            t.seen = None;
        }
    }
    if let Some(closed) = t.closed_at {
        if t.landed || t.retries >= RETRIES.len() {
            return Step::Drop;
        }
        if now.duration_since(closed) >= RETRIES[t.retries] {
            t.retries += 1;
            return Step::Retry;
        }
    }
    Step::Nothing
}

/// One followed document as the bar and the panel show it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Edit {
    pub id: String,
    pub label: String,
    pub file: String,
    /// « editing » (open, nothing new on disk), « saving » (OneDrive is writing it), « syncing » (rescanned, going
    /// out), « closed » (waiting for OneDrive's last write).
    pub phase: String,
}

static TRACKS: Lazy<Mutex<Vec<Track>>> = Lazy::new(|| Mutex::new(Vec::new()));
/// (folder id, file) rescanned and not yet reported up to date.
static SYNCING: Lazy<Mutex<Vec<(String, String)>>> = Lazy::new(|| Mutex::new(Vec::new()));

pub fn edits() -> Vec<Edit> {
    let syncing = SYNCING.lock().clone();
    let mut out: Vec<Edit> = TRACKS
        .lock()
        .iter()
        .map(|t| {
            let phase = if syncing.iter().any(|(i, f)| *i == t.id && f == t.file()) {
                "syncing"
            } else if t.seen.is_some() {
                "saving"
            } else if t.open {
                "editing"
            } else {
                "closed"
            };
            Edit { id: t.id.clone(), label: t.label.clone(), file: t.file().to_string(), phase: phase.into() }
        })
        .collect();
    for (id, file) in syncing {
        if !out.iter().any(|e| e.id == id && e.file == file) {
            let label = WATCH.lock().iter().find(|w| w.0 == id).map(|w| w.2.clone()).unwrap_or_else(|| id.clone());
            out.push(Edit { id, label, file, phase: "syncing".into() });
        }
    }
    out
}

/// A short, quiet toast about synced edits, unless turned off (Settings › General).
fn toast(app: &AppHandle, title: String, subtitle: &str) {
    if !app.state::<crate::AppState>().settings.read().sync_pause_toasts {
        return;
    }
    let id = format!("syncthing-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0));
    super::window_manager::push_toast(app, json!({ "id": id, "kind": "system", "title": title, "subtitle": subtitle, "durationMs": 4000 }));
}

/// After a rescan: « Synced ✓ » once Syncthing reports the folder up to date (checked every 3 s, 10 min at most).
fn toast_when_synced(app: AppHandle, id: String, file: String) {
    {
        let mut s = SYNCING.lock();
        if !s.iter().any(|(i, f)| *i == id && *f == file) {
            s.push((id.clone(), file.clone()));
        } else {
            return; // already waiting for this one
        }
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut ok = false;
        for _ in 0..200 {
            if let Ok(v) = call(Method::GET, &format!("/rest/db/status?folder={}", enc(&id)), None).await {
                let idle = v.get("state").and_then(Value::as_str) == Some("idle");
                let need = v.get("needTotalItems").and_then(Value::as_u64).unwrap_or(0);
                if idle && need == 0 {
                    ok = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        SYNCING.lock().retain(|(i, f)| !(*i == id && *f == file));
        if ok {
            toast(&app, format!("Synced ✓ {file}"), "Syncthing has your latest edits");
        }
        let _ = app.emit("syncthing:changed", ());
    });
}

/// Pure: a relative path as Syncthing's « sub » query value (each segment encoded, « / » kept).
pub fn enc_sub(rel: &str) -> String {
    rel.split('/').map(enc).collect::<Vec<_>>().join("/")
}

fn rescan_file(id: &str, rel: &str) -> bool {
    tauri::async_runtime::block_on(call(Method::POST, &format!("/rest/db/scan?folder={}&sub={}", enc(id), enc_sub(rel)), None)).is_ok()
}

fn expand(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some(rest) => PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(rest.trim_start_matches(['\\', '/'])),
        None => PathBuf::from(path),
    }
}

fn refresh_watch(app: &AppHandle, folders: &[Folder]) {
    // The opt-ins as stored now, not as this (possibly older) overview read them (F10).
    let auto = autos(&app.state::<crate::AppState>().db);
    let next: Vec<(String, PathBuf, String)> = folders
        .iter()
        .filter(|f| !f.locked && auto.contains(&f.id))
        .map(|f| (f.id.clone(), expand(&f.path), f.label.clone()))
        .take(MAX_WATCHED)
        .collect();
    let mut cur = WATCH.lock();
    if *cur != next {
        *cur = next;
        *KICK.0.lock() = true;
        KICK.1.notify_all();
    }
}

/// Waits this long, or until a folder is opted in or out.
fn wait_or_kick(time: Duration) {
    let mut kicked = KICK.0.lock();
    if !*kicked {
        KICK.1.wait_for(&mut kicked, time);
    }
    *kicked = false;
}

/// Builds 83 to 85 paused folders while a deck was open. Resume any pause Herzbar made, once, and forget the records.
fn release_old_holds(app: &AppHandle) -> bool {
    let db = &app.state::<crate::AppState>().db;
    let held = helds(db);
    let mut all = true;
    for (id, h) in &held {
        if !h.overridden && plain_id(id) && !owned_by_syncfit(id) && tauri::async_runtime::block_on(set_paused_raw(id, false)).is_err() {
            all = false;
        }
    }
    if all && !held.is_empty() {
        let _ = save_helds(db, &BTreeMap::new());
    }
    all
}

/// Everything one 3 s turn needs to remember.
#[derive(Default)]
struct Watcher {
    /// The last known open Office documents (kept while Office does not answer).
    docs: Vec<PathBuf>,
    /// The last complete lock-file look per folder.
    locks: HashMap<String, Vec<String>>,
    ticks: u64,
}

impl Watcher {
    /// One turn; false when nothing is open or followed (the loop then waits longer).
    fn turn(&mut self, app: &AppHandle, list: &[(String, PathBuf, String)]) -> bool {
        let now = Instant::now();
        // Perf (build 103): Office lock files exist only while Office runs, so without it neither COM nor the tree walk
        // (every followed folder, every 30 s: the busiest Herzbar thread at idle after the main one) can find anything.
        let office = super::office_docs::office_running();
        if !office {
            self.docs.clear();
            self.locks.clear();
        } else if let Some(d) = super::office_docs::open_local_documents() {
            self.docs = d;
        }
        if office && self.ticks % 10 == 0 {
            for (id, root, _) in list {
                if let Scan::Locks(l) = find_locks(root) {
                    self.locks.insert(id.clone(), l); // an incomplete look keeps the last one
                }
            }
            self.locks.retain(|id, _| list.iter().any(|w| w.0 == *id));
        }
        self.ticks += 1;
        // What is open in each followed folder now.
        let mut open: Vec<(String, String, String, PathBuf)> = Vec::new();
        for (id, root, label) in list {
            for d in &self.docs {
                if let Some(rel) = super::office_docs::relative_to(root, d) {
                    open.push((id.clone(), label.clone(), rel, d.clone()));
                }
            }
            for rel in self.locks.get(id).into_iter().flatten() {
                if !open.iter().any(|o| o.0 == *id && o.2.eq_ignore_ascii_case(rel)) {
                    open.push((id.clone(), label.clone(), rel.clone(), root.join(rel.replace('/', "\\"))));
                }
            }
        }
        let before = edits();
        let mut work: Vec<(Track, Step)> = Vec::new();
        {
            let mut tracks = TRACKS.lock();
            tracks.retain(|t| list.iter().any(|w| w.0 == t.id)); // folder no longer followed
            for t in tracks.iter_mut() {
                let is_open = open.iter().any(|o| o.0 == t.id && o.2.eq_ignore_ascii_case(&t.rel));
                t.set_open(is_open, now);
            }
            for (id, label, rel, path) in &open {
                if !tracks.iter().any(|t| t.id == *id && t.rel.eq_ignore_ascii_case(rel)) && tracks.len() < 32 {
                    tracks.push(Track::new(id, label, rel, path.clone(), sig_of(path)));
                }
            }
            for t in tracks.iter_mut() {
                let st = step(t, sig_of(&t.path), now);
                if st != Step::Nothing {
                    work.push((t.clone(), st));
                }
            }
            tracks.retain(|t| !work.iter().any(|(w, s)| *s == Step::Drop && w.id == t.id && w.rel == t.rel));
        }
        for (t, st) in work {
            match st {
                Step::Scan => {
                    if rescan_file(&t.id, &t.rel) {
                        toast(app, format!("Syncing your edits to {}…", t.file()), &t.label);
                        toast_when_synced(app.clone(), t.id.clone(), t.file().to_string());
                    }
                }
                Step::Retry => {
                    let _ = rescan_file(&t.id, &t.rel);
                }
                _ => {}
            }
        }
        if edits() != before {
            let _ = app.emit("syncthing:changed", ());
        }
        office || !TRACKS.lock().is_empty()
    }
}

/// Re-reads Syncthing's folders (paths, opt-ins) into WATCH; false while Syncthing is unreachable.
fn reload(app: &AppHandle) -> bool {
    tauri::async_runtime::block_on(overview(app)).is_ok()
}

/// The « Sync my edits » watcher: a 3 s turn while any folder is opted in (COM is only asked while PowerPoint,
/// Excel or Word runs; lock files are looked for every 30 s); otherwise it idles and re-reads Syncthing every 24 s.
pub fn start(app: AppHandle) {
    let _ = std::thread::Builder::new().name("lucent-syncthing".into()).spawn(move || {
        let wanted = |app: &AppHandle| {
            let db = &app.state::<crate::AppState>().db;
            !autos(db).is_empty() || !helds(db).is_empty()
        };
        let mut loaded = wanted(&app) && reload(&app);
        let mut released = false;
        let mut w = Watcher::default();
        let mut tried = Instant::now();
        let mut busy = true;
        loop {
            // 3 s while a document is open or tracked; 12 s otherwise (opening one in Office is noticed within 12 s,
            // and the « sync my edits » scan only matters once it is saved and closed).
            wait_or_kick(Duration::from_secs(if busy { 3 } else { 12 }));
            // Syncthing's configuration changed (a path moved): read it again (F10).
            if REFRESH.swap(false, Ordering::Relaxed) && wanted(&app) {
                loaded = reload(&app);
            }
            if loaded && !released {
                released = release_old_holds(&app);
            }
            let list = WATCH.lock().clone();
            if list.is_empty() {
                if !TRACKS.lock().is_empty() {
                    TRACKS.lock().clear();
                    let _ = app.emit("syncthing:changed", ());
                }
                busy = false;
                // Syncthing may simply not be up yet (F9): retry every other turn (24 s) while anything is opted in.
                if tried.elapsed() >= Duration::from_secs(24) {
                    tried = Instant::now();
                    if wanted(&app) {
                        loaded = reload(&app);
                    }
                }
                continue;
            }
            busy = w.turn(&app, &list);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Starting Syncthing the way its autostart does
// ---------------------------------------------------------------------------------------------

/// Pure: a Run-key command line as program and arguments.
pub fn split_command(cmd: &str) -> Option<(String, Option<String>)> {
    let cmd = cmd.trim();
    let (exe, rest) = if let Some(q) = cmd.strip_prefix('"') {
        let end = q.find('"')?;
        (q[..end].to_string(), q[end + 1..].trim())
    } else {
        let lower = cmd.to_ascii_lowercase();
        let end = lower.find(".exe").map(|i| i + 4).unwrap_or(cmd.len());
        (cmd[..end].to_string(), cmd[end..].trim())
    };
    if exe.is_empty() {
        return None;
    }
    Some((exe, (!rest.is_empty()).then(|| rest.to_string())))
}

fn run_entries() -> Vec<String> {
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegEnumValueW, RegOpenKeyExW};
    let mut out = Vec::new();
    let sub = super::wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let mut key = HKEY::default();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, windows::core::PCWSTR(sub.as_ptr()), None, KEY_READ, &mut key).is_err() {
            return out;
        }
        for i in 0..256u32 {
            let mut name = [0u16; 512];
            let mut name_len = name.len() as u32;
            let mut data = vec![0u8; 4096];
            let mut data_len = data.len() as u32;
            let r = RegEnumValueW(key, i, Some(windows::core::PWSTR(name.as_mut_ptr())), &mut name_len, None, None, Some(data.as_mut_ptr()), Some(&mut data_len));
            if r == windows::Win32::Foundation::ERROR_NO_MORE_ITEMS {
                break;
            }
            if r.is_err() {
                continue; // a value too big for the buffers (not Syncthing's): skip it (F15)
            }
            let units: Vec<u16> = data[..data_len as usize].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            out.push(super::from_wide(&units));
        }
        let _ = RegCloseKey(key);
    }
    out
}

/// Pure: a command line that runs syncthing.exe itself (not a tray program with a like name).
pub fn runs_syncthing(cmd: &str) -> Option<(String, Option<String>)> {
    split_command(cmd).filter(|(exe, _)| exe.rsplit(['\\', '/']).next().is_some_and(|f| f.eq_ignore_ascii_case("syncthing.exe")))
}

/// Its sign-in task first (syncfit's; running it again while Syncthing runs changes nothing), else its Run entry.
pub fn start_syncthing() -> R<()> {
    use std::os::windows::process::CommandExt;
    let task = std::process::Command::new("schtasks.exe").args(["/Run", "/TN", "Syncthing"]).creation_flags(0x0800_0000).output();
    if task.is_ok_and(|o| o.status.success()) {
        return Ok(());
    }
    if let Some((exe, args)) = run_entries().iter().find_map(|c| runs_syncthing(c)) {
        return super::apps_enum::shell_open(&exe, args.as_deref());
    }
    Err("Syncthing's sign-in task was not found".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_silent_syncthing_is_starting_stuck_or_not_running() {
        let s = Duration::from_secs;
        // 2026-12-22 on the XPS: signed in, no process yet; then the process up and its API silent for 2 min 42 s.
        assert_eq!(why_silent(None, s(66)), STARTING);
        assert_eq!(why_silent(Some(Some(s(160))), s(280)), STARTING);
        // Started by hand long after signing in.
        assert_eq!(why_silent(Some(Some(s(5))), s(90_000)), STARTING);
        assert_eq!(why_silent(None, s(600)), NOT_RUNNING);
        assert_eq!(why_silent(Some(Some(s(3600))), s(90_000)), NOT_ANSWERING);
        assert_eq!(why_silent(Some(None), s(90_000)), NOT_ANSWERING);
    }

    #[test]
    fn only_syncthing_itself_is_started() {
        assert_eq!(runs_syncthing(r#""C:\Apps\Syncthing\Syncthing.exe" --no-browser"#), Some((r"C:\Apps\Syncthing\Syncthing.exe".into(), Some("--no-browser".into()))));
        assert_eq!(runs_syncthing(r"C:\Apps\syncthing\syncthingtray.exe"), None);
        assert_eq!(runs_syncthing(r"C:\Apps\syncthing\tray.exe --syncthing.exe"), None);
    }


    fn ev(kind: &str, data: Value) -> Value {
        json!({ "type": kind, "data": data })
    }

    #[test]
    fn progress_from_events_covers_pulls_and_uploads() {
        let t0 = Instant::now();
        let mut p = Progress::default();
        p.labels.insert("nclh".into(), "NCLH Pitch Comp".into());
        assert_eq!(p.summary(t0), None);

        // An upload: rec-dev has 40 % of the folder.
        p.note(&ev("FolderCompletion", json!({"folder": "nclh", "device": "REC", "completion": 40.0, "needBytes": 900})), t0);
        assert_eq!(p.summary(t0), Some(SyncProgress { label: "NCLH Pitch Comp".into(), pct: 40.0, count: 1 }));

        // A pull elsewhere at 80 %: two folders, averaged.
        p.note(&ev("StateChanged", json!({"folder": "mktg", "from": "idle", "to": "syncing"})), t0);
        p.note(&ev("FolderSummary", json!({"folder": "mktg", "summary": {"globalBytes": 1000, "inSyncBytes": 800}})), t0);
        assert_eq!(p.summary(t0), Some(SyncProgress { label: "2 folders".into(), pct: 60.0, count: 2 }));

        // The pull ends; the upload stalls (device went offline) and expires.
        p.note(&ev("StateChanged", json!({"folder": "mktg", "from": "syncing", "to": "idle"})), t0);
        assert_eq!(p.summary(t0 + Duration::from_secs(60)).map(|s| s.count), Some(1));
        assert_eq!(p.summary(t0 + UPLOAD_STALE), None);

        // Done uploading, and syncfit's own folders never show.
        p.note(&ev("FolderCompletion", json!({"folder": "nclh", "device": "REC", "completion": 100.0, "needBytes": 0})), t0);
        p.note(&ev("StateChanged", json!({"folder": "rec-dev-outbox", "to": "syncing"})), t0);
        assert_eq!(p.summary(t0), None);
    }

    use super::*;

    #[test]
    fn the_gui_key_and_port_come_from_config_xml_and_stay_on_loopback() {
        let xml = r#"<configuration><folder id="x"></folder><gui enabled="true" tls="false" debugging="false">
            <address>0.0.0.0:8385</address><apikey>AbC-123_x</apikey></gui></configuration>"#;
        assert_eq!(parse_gui(xml), Some(("http://127.0.0.1:8385".into(), "AbC-123_x".into())));
        let tls = r#"<gui tls="true"><apikey>k</apikey></gui>"#;
        assert_eq!(parse_gui(tls), Some(("https://127.0.0.1:8384".into(), "k".into())));
        assert_eq!(parse_gui(r#"<gui><apikey>bad key"</apikey></gui>"#), None);
        assert_eq!(parse_gui("<configuration/>"), None);
    }

    #[test]
    fn only_plain_single_segment_ids_reach_a_request_path() {
        assert!(plain_id("ur9r9-veswm") && plain_id("pitchcomp-nclh") && plain_id("a.b_c"));
        for bad in ["", ".", "..", "a/b", "a\\b", "x/../rec-dev-send", "a%2Fb", "a b"] {
            assert!(!plain_id(bad) && editable(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_tree_scan_finds_locks_and_only_calls_a_complete_one_clear() {
        let root = std::env::temp_dir().join(format!("lucent-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("deck").join(".stversions")).unwrap();
        std::fs::write(root.join("deck").join(".stversions").join("~$Old.pptx"), "").unwrap();
        assert_eq!(find_locks(&root), Scan::Locks(vec![]), "Syncthing's versions folder is not looked into");
        std::fs::write(root.join("deck").join("~$Deck.pptx"), "").unwrap();
        std::fs::write(root.join("~$Top.xlsx"), "").unwrap();
        assert_eq!(find_locks(&root), Scan::Locks(vec!["Top.xlsx".into(), "deck/Deck.pptx".into()]));
        assert_eq!(find_locks(&root.join("missing")), Scan::Incomplete);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn syncfit_folders_are_never_editable() {
        for id in ["fit-control", "fit-status", "rec-dev-receipts", "rec-dev-send", "rec-dev-outbox", "rec-dev-phone"] {
            assert!(owned_by_syncfit(id) && editable(id).is_err(), "{id}");
        }
        assert!(editable("pitchcomp-nclh").is_ok());
        assert!(shown_locked("rec-dev-outbox") && !shown_locked("fit-control"));
    }

    #[test]
    fn a_folder_row_reads_progress_and_the_last_file() {
        let cfg = json!({"id": "pitchcomp-nclh", "label": "NCLH Pitch Comp", "path": "C:\\x", "type": "sendonly", "paused": false,
            "devices": [{"deviceID": "ME"}, {"deviceID": "REC"}]});
        let status = json!({"state": "syncing", "globalBytes": 400, "inSyncBytes": 100, "needTotalItems": 3, "errors": 0, "pullErrors": 1});
        let stats = json!({"lastScan": "2026-12-10T10:00:00Z", "lastFile": {"at": "2026-12-10T09:59:00Z", "filename": "Deck.pptx"}});
        let f = folder_row(&cfg, Some(&status), Some(&stats), "ME", true);
        assert_eq!((f.state.as_str(), f.completion, f.need_items, f.errors), ("syncing", Some(25.0), 3, 1));
        assert_eq!(f.devices, vec!["REC".to_string()]);
        assert_eq!(f.last_file.as_deref(), Some("Deck.pptx"));
        assert!(f.auto_pause && !f.locked);
        let paused = folder_row(&json!({"id": "a", "paused": true, "lastScan": null}), None, Some(&json!({"lastScan": "0001-01-01T00:00:00Z"})), "ME", false);
        assert_eq!((paused.state.as_str(), paused.completion, paused.last_scan), ("paused", None, None));
        assert_eq!(paused.label, "a");
        let locked = folder_row(&json!({"id": "rec-dev-outbox"}), None, None, "ME", true);
        assert!(locked.locked && !locked.auto_pause);
    }

    #[test]
    fn office_owner_lock_files_are_recognised() {
        assert_eq!(office_lock("~$Deck v3.pptx"), Some("Deck v3.pptx"));
        assert_eq!(office_lock("~$model.XLSX"), Some("model.XLSX"));
        assert_eq!(office_lock("~$notes.txt"), None);
        assert_eq!(office_lock("Deck.pptx"), None);
        assert_eq!(office_lock("~WRL0001.tmp"), None);
    }

    #[test]
    fn an_edit_is_rescanned_once_it_lands_and_holds_still() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let a = Sig { mtime: 1, size: 10 };
        let b = Sig { mtime: 2, size: 12 };
        let mut t = Track::new("f", "F", "v3/Deck.pptx", PathBuf::from("x"), Some(a));
        assert_eq!(t.file(), "Deck.pptx");
        assert_eq!(step(&mut t, Some(a), at(0)), Step::Nothing, "open, nothing new on disk");
        assert_eq!(step(&mut t, Some(b), at(3)), Step::Nothing, "OneDrive is writing");
        assert!(t.seen.is_some());
        assert_eq!(step(&mut t, Some(b), at(6)), Step::Nothing, "not still for 5 s yet");
        assert_eq!(step(&mut t, Some(b), at(8)), Step::Scan);
        assert_eq!(step(&mut t, Some(b), at(11)), Step::Nothing, "scanned once, not again");
        // Closed without a new write: looks at 1, 2 and 5 minutes, then done.
        t.set_open(false, at(20));
        assert_eq!(step(&mut t, Some(b), at(30)), Step::Nothing);
        assert_eq!(step(&mut t, Some(b), at(80)), Step::Retry);
        assert_eq!(step(&mut t, Some(b), at(83)), Step::Nothing);
        assert_eq!(step(&mut t, Some(b), at(140)), Step::Retry);
        assert_eq!(step(&mut t, Some(b), at(320)), Step::Retry);
        assert_eq!(step(&mut t, Some(b), at(323)), Step::Drop);
    }

    #[test]
    fn a_write_after_the_close_ends_the_wait_and_reopening_starts_over() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let (a, b) = (Sig { mtime: 1, size: 10 }, Sig { mtime: 2, size: 10 });
        let mut t = Track::new("f", "F", "Deck.pptx", PathBuf::from("x"), Some(a));
        t.set_open(false, at(0));
        assert_eq!(step(&mut t, Some(b), at(10)), Step::Nothing);
        assert_eq!(step(&mut t, Some(b), at(15)), Step::Scan, "OneDrive wrote the close");
        assert_eq!(step(&mut t, Some(b), at(18)), Step::Drop);
        let mut u = Track::new("f", "F", "Deck.pptx", PathBuf::from("x"), Some(a));
        u.set_open(false, at(0));
        assert_eq!(step(&mut u, Some(a), at(61)), Step::Retry);
        u.set_open(true, at(62));
        assert_eq!((u.closed_at, u.retries), (None, 0));
        assert_eq!(step(&mut u, Some(a), at(500)), Step::Nothing, "open again: no timed looks");
        // A file that only appears later (a placeholder not there yet) is taken as it is, not as an edit.
        let mut v = Track::new("f", "F", "New.pptx", PathBuf::from("x"), None);
        assert_eq!(step(&mut v, None, at(0)), Step::Nothing);
        assert_eq!(step(&mut v, Some(a), at(3)), Step::Nothing);
        assert_eq!(v.base, Some(a));
    }

    #[test]
    fn sub_paths_and_folder_errors_read_right() {
        assert_eq!(enc_sub("Pitch Comp/Deck v3.pptx"), "Pitch%20Comp/Deck%20v3.pptx");
        let v = json!({"folder": "f", "errors": [{"path": "Deck.pptx", "error": "permission denied"}]});
        assert_eq!(first_error(&v).as_deref(), Some("Deck.pptx: permission denied"));
        assert_eq!(first_error(&json!({"errors": []})), None);
        assert_eq!(first_error(&json!({"errors": null})), None);
        // The XPS, 2026-12-20: a pitch open in Word. Two such files are still nothing to act on; one real error is.
        let open = "hashing: open C:\\x\\Pitch.docx: The process cannot access the file because it is being used by another process.";
        assert!(all_open_elsewhere(&json!({"errors": [{"path": "Pitch.docx", "error": open}, {"path": "~$Pitch.docx", "error": open}]})));
        assert!(!all_open_elsewhere(&json!({"errors": [{"path": "Pitch.docx", "error": open}, {"path": "Deck.pptx", "error": "permission denied"}]})));
        assert!(!all_open_elsewhere(&json!({"errors": []})));
        assert!(!all_open_elsewhere(&json!({"errors": null})));
    }

    #[test]
    fn new_ids_are_slugs_with_a_suffix_and_never_look_like_syncfits() {
        assert_eq!(new_id("NCLH Pitch Comp", "x7k2q"), "nclh-pitch-comp-x7k2q");
        assert_eq!(new_id("  Deck (v2)!! ", "aaaaa"), "deck-v2-aaaaa");
        assert_eq!(new_id("日本", "aaaaa"), "folder-aaaaa");
        assert_eq!(new_id("rec-dev-thing", "aaaaa"), "folder-rec-dev-thing-aaaaa");
        assert_eq!(new_id("fit", "aaaaa"), "folder-fit-aaaaa", "« fit » plus the suffix would look like syncfit's");
        assert_eq!(new_id("Rec Dev", "aaaaa"), "folder-rec-dev-aaaaa");
        assert_eq!(suffix().len(), 5);
    }

    #[test]
    fn device_lists_keep_existing_entries_and_this_pc() {
        let existing = vec![json!({"deviceID": "REC", "introducedBy": "", "encryptionPassword": ""}), json!({"deviceID": "OLD"})];
        let out = device_entries(&existing, &["REC".into(), "NEW".into(), "REC".into()], "ME");
        assert_eq!(out, vec![json!({"deviceID": "ME"}), existing[0].clone(), json!({"deviceID": "NEW"})]);
    }

    #[test]
    fn run_key_commands_split_into_program_and_arguments() {
        assert_eq!(split_command(r#""C:\P\syncthingtray.exe" --wait"#), Some((r"C:\P\syncthingtray.exe".into(), Some("--wait".into()))));
        assert_eq!(split_command(r"C:\P\syncthing.exe -no-browser"), Some((r"C:\P\syncthing.exe".into(), Some("-no-browser".into()))));
        assert_eq!(split_command(r"C:\P\syncthing.exe"), Some((r"C:\P\syncthing.exe".into(), None)));
        assert_eq!(split_command(r#""unterminated"#), None);
    }
}
