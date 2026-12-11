//! Syncthing's folders without its web page (Richard, 2026-12-10: « replaces the syncthing website … i need to manually
//! pause and restart that specific folder for a deck sync when im editing a deck on powerpoint »; « maybe also make it
//! so that i can add folders remove organize as well »).
//!
//! Everything goes through the local REST API (never config.xml, which is only read for the GUI port and API key).
//! The key is read at run time, kept in memory, sent as X-API-Key to 127.0.0.1 only, re-read on a 401/403, and never
//! stored, logged or handed to the page. syncfit's own folders (`fit-*`, `rec-dev-*`) are never changed: the backend
//! refuses, whatever the page asks.
//!
//! Auto-pause (opt-in per folder): a watcher thread sleeps on a change notification over each such folder's tree.
//! While an Office owner lock file (`~$name.pptx`, …) exists there, the folder is paused; once the last one is gone
//! for 5 s, Lucent resumes it and asks for a rescan. Lucent only ever resumes a pause it made itself, and a manual
//! Resume while the deck is still open wins until the lock goes.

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

pub const NOT_RUNNING: &str = "Syncthing isn't running";
const AUTO_KEY: &str = "syncthing_autopause";
const HELD_KEY: &str = "syncthing_lucent_paused";
/// The last lock file must stay gone this long (PowerPoint's save renames settle) before Lucent resumes.
const SETTLE: Duration = Duration::from_secs(5);
const EVENTS: &str = "FolderSummary,FolderPaused,FolderResumed,ConfigSaved,StateChanged,FolderCompletion,FolderErrors,FolderScanProgress";
const OFFICE: [&str; 9] = ["pptx", "ppt", "pptm", "xlsx", "xls", "xlsm", "docx", "doc", "docm"];

static CLIENT: Lazy<Client> = Lazy::new(|| client(Duration::from_secs(10)));
static LONG: Lazy<Client> = Lazy::new(|| client(Duration::from_secs(80)));
static API: Lazy<Mutex<Option<Api>>> = Lazy::new(|| Mutex::new(None));
/// Folders under auto-pause with their paths, for the watcher; KICK makes it reopen its notifications.
static WATCH: Lazy<Mutex<Vec<(String, PathBuf)>>> = Lazy::new(|| Mutex::new(Vec::new()));
static KICK: AtomicBool = AtomicBool::new(true);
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

/// syncfit's folders: never paused, edited or removed from Lucent.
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
    // Whatever address the GUI listens on, Lucent talks to this PC only: the key never leaves it.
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
        let Ok(res) = req.send().await else { return Err(NOT_RUNNING.into()) };
        let status = res.status();
        if status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED {
            if attempt == 0 {
                continue; // the key may have changed: read it again once
            }
            return Err("Syncthing refused Lucent's key".into());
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
    Err("Syncthing refused Lucent's key".into())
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
    /// The lock file's document name (without « ~$ »).
    pub file: String,
    /// Resumed by hand while the document was still open: Lucent leaves it alone until the lock goes.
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
    pub auto_pause: bool,
    pub held: Option<Held>,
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
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn real_time(v: Option<&Value>) -> Option<String> {
    // Syncthing reports « never » as the zero time.
    v.and_then(Value::as_str).filter(|t| !t.starts_with("0001-") && !t.starts_with("1970-")).map(String::from)
}

/// Pure: one folder's row from its config, db/status (none while paused) and stats/folder entries.
pub fn folder_row(cfg: &Value, status: Option<&Value>, stats: Option<&Value>, my_id: &str, auto: bool, held: Option<&Held>) -> Folder {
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
        held: held.cloned(),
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

/// One folder's ownership record, read and written fresh (never a stale snapshot of the whole map).
fn set_held(db: &Db, id: &str, held: Option<Held>) -> R<()> {
    let mut map = helds(db);
    match held {
        Some(h) => map.insert(id.to_string(), h),
        None => map.remove(id),
    };
    save_helds(db, &map)
}

pub async fn overview(app: &AppHandle) -> R<Overview> {
    start_events(app.clone());
    let cfg = call(Method::GET, "/rest/config/folders", None).await?;
    let devices = call(Method::GET, "/rest/config/devices", None).await?;
    let my_id = call(Method::GET, "/rest/system/status", None).await.map(|v| s(&v, "myID")).unwrap_or_default();
    let connections = call(Method::GET, "/rest/system/connections", None).await.unwrap_or(Value::Null);
    let stats = call(Method::GET, "/rest/stats/folder", None).await.unwrap_or(Value::Null);
    let db = &app.state::<crate::AppState>().db;
    let (auto, held) = (autos(db), helds(db));
    let mut folders = Vec::new();
    for f in cfg.as_array().into_iter().flatten() {
        let id = s(f, "id");
        if owned_by_syncfit(&id) && !shown_locked(&id) {
            continue;
        }
        let paused = f.get("paused").and_then(Value::as_bool).unwrap_or(false);
        let status = if paused { None } else { call(Method::GET, &format!("/rest/db/status?folder={}", enc(&id)), None).await.ok() };
        folders.push(folder_row(f, status.as_ref(), stats.get(&id), &my_id, auto.contains(&id), held.get(&id)));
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
    Ok(Overview { folders, devices })
}

/// Pure: a folder id Lucent may put in a request path: one segment of plain characters (no separators or dot
/// segments a router could resolve to another folder's route).
pub fn plain_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id != "." && id != ".." && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn editable(id: &str) -> R<()> {
    if !plain_id(id) {
        Err("Lucent only changes folders with a plain id".into())
    } else if owned_by_syncfit(id) {
        Err("This folder belongs to syncfit: Lucent never changes it".into())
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
    let db = &app.state::<crate::AppState>().db;
    let held = helds(db).remove(id);
    if paused {
        set_held(db, id, None)?; // his own pause from now on: Lucent never resumes it
    } else if let Some(h) = held {
        set_held(db, id, Some(Held { overridden: true, ..h }))?;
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
        if !on {
            // Release Lucent's own pause first; on failure both records stay, so nothing is stranded (F4).
            if let Some(h) = helds(db).remove(id) {
                if !h.overridden {
                    set_paused_raw(id, false).await?;
                }
                set_held(db, id, None)?;
            }
        }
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
    let _ = set_held(db, id, None);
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
                    if !list.is_empty() {
                        if list.iter().any(|e| e.get("type").and_then(Value::as_str) == Some("ConfigSaved")) {
                            REFRESH.store(true, Ordering::Relaxed);
                            KICK.store(true, Ordering::Relaxed);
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
// Auto-pause while an Office document is open in the folder
// ---------------------------------------------------------------------------------------------

/// Pure: an Office owner lock file (« ~$Deck.pptx »), as the document name it stands for.
pub fn office_lock(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("~$")?;
    let ext = Path::new(rest).extension()?.to_str()?.to_ascii_lowercase();
    OFFICE.contains(&ext.as_str()).then_some(rest)
}

/// What a look through a folder's tree found.
#[derive(Debug, Clone, PartialEq)]
pub enum Scan {
    Lock(String),
    /// Every directory read, no lock file.
    Clear,
    /// A directory could not be read, or the tree is too big: not proof that the document was closed (F6).
    Incomplete,
}

/// Office lock files in the folder's tree (Syncthing's own .stfolder / .stversions skipped, at most 50 000 entries).
pub fn find_lock(root: &Path) -> Scan {
    let mut stack = vec![root.to_path_buf()];
    let mut seen = 0usize;
    let mut complete = true;
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            complete = false;
            continue;
        };
        for e in read {
            let Ok(e) = e else {
                complete = false;
                continue;
            };
            seen += 1;
            if seen > 50_000 {
                return Scan::Incomplete;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else {
                complete = false;
                continue;
            };
            if kind.is_dir() {
                if name != ".stfolder" && name != ".stversions" {
                    stack.push(e.path());
                }
            } else if let Some(doc) = office_lock(&name) {
                return Scan::Lock(doc.to_string());
            }
        }
    }
    if complete { Scan::Clear } else { Scan::Incomplete }
}

#[derive(Debug, PartialEq)]
pub enum Act {
    Nothing,
    Pause(String),
    Note(String),
    /// Resumed by hand while the document is open.
    Override,
    /// The hold ended without Lucent resuming (he resumed or took it over).
    Forget,
    Resume,
}

/// Pure: what the watcher does for one folder.
pub fn decide(lock: Option<&str>, paused: bool, held: Option<&Held>, clear_for: Duration) -> Act {
    match (lock, held) {
        (Some(file), None) => {
            if paused { Act::Nothing } else { Act::Pause(file.to_string()) } // a pause he made stays his
        }
        (Some(file), Some(h)) => {
            if h.overridden {
                Act::Nothing
            } else if !paused {
                Act::Override
            } else if h.file != file {
                Act::Note(file.to_string())
            } else {
                Act::Nothing
            }
        }
        (None, Some(h)) => {
            if h.overridden || !paused {
                Act::Forget
            } else if clear_for >= SETTLE {
                Act::Resume
            } else {
                Act::Nothing
            }
        }
        (None, None) => Act::Nothing,
    }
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
    let next: Vec<(String, PathBuf)> = folders
        .iter()
        .filter(|f| !f.locked && auto.contains(&f.id))
        .map(|f| (f.id.clone(), expand(&f.path)))
        .take(MAX_WATCHED)
        .collect();
    let mut cur = WATCH.lock();
    if *cur != next {
        *cur = next;
        KICK.store(true, Ordering::Relaxed);
    }
}

/// One folder's turn, under TRANSITION: everything is read fresh (opt-in, ownership, « paused ») and the ownership
/// record is written before Syncthing is asked to pause (F3, F5). Returns whether a resume is still settling.
fn evaluate_one(app: &AppHandle, id: &str, path: &Path, clear_since: &mut HashMap<String, Instant>) -> (bool, bool) {
    let db = &app.state::<crate::AppState>().db;
    let scan = find_lock(path);
    let lock = match &scan {
        Scan::Lock(f) => Some(f.clone()),
        Scan::Clear => None,
        Scan::Incomplete => {
            clear_since.remove(id);
            return (helds(db).contains_key(id), false); // keep whatever holds; look again soon
        }
    };
    let _turn = TRANSITION.blocking_lock();
    let held = helds(db).get(id).cloned();
    if lock.is_some() {
        clear_since.remove(id);
        if !autos(db).contains(&id.to_string()) {
            return (false, false); // auto-pause was turned off meanwhile
        }
    }
    if lock.is_none() && held.is_none() {
        clear_since.remove(id);
        return (false, false);
    }
    let Ok(cfg) = tauri::async_runtime::block_on(call(Method::GET, &format!("/rest/config/folders/{}", enc(id)), None)) else { return (held.is_some(), false) };
    let paused = cfg.get("paused").and_then(Value::as_bool).unwrap_or(false);
    let clear_for = if lock.is_none() { clear_since.entry(id.to_string()).or_insert_with(Instant::now).elapsed() } else { Duration::ZERO };
    let mut changed = false;
    match decide(lock.as_deref(), paused, held.as_ref(), clear_for) {
        Act::Nothing => {}
        Act::Pause(file) => {
            // Ownership first: should Lucent stop right after the pause, the record already says it is ours.
            if set_held(db, id, Some(Held { file, overridden: false })).is_ok() {
                if tauri::async_runtime::block_on(set_paused_raw(id, true)).is_err() {
                    let _ = set_held(db, id, None);
                }
                changed = true;
            }
        }
        Act::Note(file) => changed = set_held(db, id, Some(Held { file, overridden: false })).is_ok(),
        Act::Override => changed = set_held(db, id, held.map(|h| Held { overridden: true, ..h })).is_ok(),
        Act::Forget => {
            changed = set_held(db, id, None).is_ok();
            clear_since.remove(id);
        }
        Act::Resume => {
            if tauri::async_runtime::block_on(set_paused_raw(id, false)).is_ok() {
                let _ = set_held(db, id, None);
                clear_since.remove(id);
                changed = true;
            }
        }
    }
    let settling = lock.is_none() && helds(db).contains_key(id);
    (settling, changed)
}

fn evaluate(app: &AppHandle, list: &[(String, PathBuf)], clear_since: &mut HashMap<String, Instant>) -> bool {
    let mut pending = false;
    let mut changed = false;
    for (id, path) in list {
        let (p, c) = evaluate_one(app, id, path, clear_since);
        pending |= p;
        changed |= c;
    }
    if changed {
        let _ = app.emit("syncthing:changed", ());
    }
    pending
}

/// Re-reads Syncthing's folders (paths, opt-ins) into WATCH; false while Syncthing is unreachable.
fn reload(app: &AppHandle) -> bool {
    tauri::async_runtime::block_on(overview(app)).is_ok()
}

/// The auto-pause watcher. It reads the folders at start (when any is under auto-pause or held), then sleeps on
/// change notifications over those trees; a 2 s tick only runs while a resume is settling or a scan was incomplete.
pub fn start(app: AppHandle) {
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::Storage::FileSystem::{FILE_NOTIFY_CHANGE_FILE_NAME, FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification};
    use windows::Win32::System::Threading::WaitForMultipleObjects;
    use windows::core::PCWSTR;

    let _ = std::thread::Builder::new().name("lucent-syncthing".into()).spawn(move || {
        let wanted = |app: &AppHandle| {
            let db = &app.state::<crate::AppState>().db;
            !autos(db).is_empty() || !helds(db).is_empty()
        };
        let mut loaded = wanted(&app) && reload(&app);
        let mut clear_since: HashMap<String, Instant> = HashMap::new();
        loop {
            KICK.store(false, Ordering::Relaxed);
            // Syncthing's configuration changed (a path moved): read it again before watching (F10).
            if REFRESH.swap(false, Ordering::Relaxed) && wanted(&app) {
                loaded = reload(&app);
            }
            let list = WATCH.lock().clone();
            if list.is_empty() {
                // Nothing watched yet: Syncthing may simply not be up (F9). Retry every 30 s while anything is opted
                // in or held; otherwise wait for the panel to turn auto-pause on.
                for _ in 0..15 {
                    std::thread::sleep(Duration::from_secs(2));
                    if KICK.load(Ordering::Relaxed) {
                        break;
                    }
                }
                if wanted(&app) && (!loaded || WATCH.lock().is_empty()) {
                    loaded = reload(&app);
                }
                continue;
            }
            let handles: Vec<HANDLE> = list
                .iter()
                .filter_map(|(_, p)| {
                    let w = super::wide(&p.to_string_lossy());
                    unsafe { FindFirstChangeNotificationW(PCWSTR(w.as_ptr()), true, FILE_NOTIFY_CHANGE_FILE_NAME) }.ok()
                })
                .collect();
            let mut pending = evaluate(&app, &list, &mut clear_since);
            let mut idle_ticks = 0u32;
            let mut failed = false;
            while !KICK.load(Ordering::Relaxed) {
                if handles.is_empty() {
                    std::thread::sleep(Duration::from_secs(10));
                    pending = evaluate(&app, &list, &mut clear_since);
                    continue;
                }
                let woke = unsafe { WaitForMultipleObjects(&handles, false, 2_000) };
                if woke == WAIT_TIMEOUT {
                    idle_ticks += 1;
                    // Settling, or a 5 min safety pass (a missed notification).
                    if pending || idle_ticks >= 150 {
                        idle_ticks = 0;
                        pending = evaluate(&app, &list, &mut clear_since);
                    }
                    continue;
                }
                let i = woke.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
                if i >= handles.len() {
                    failed = true; // failed or abandoned: reopen, after a pause (no hot loop, F12)
                    break;
                }
                std::thread::sleep(Duration::from_millis(300)); // Office writes the lock and the temp files together
                if unsafe { FindNextChangeNotification(handles[i]) }.is_err() {
                    failed = true;
                    break;
                }
                pending = evaluate(&app, &list, &mut clear_since);
            }
            for h in handles {
                unsafe {
                    let _ = FindCloseChangeNotification(h);
                }
            }
            if failed {
                std::thread::sleep(Duration::from_secs(5));
            }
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

pub fn start_syncthing() -> R<()> {
    if let Some((exe, args)) = run_entries().iter().find(|c| c.to_ascii_lowercase().contains("syncthing")).and_then(|c| split_command(c)) {
        return super::apps_enum::shell_open(&exe, args.as_deref());
    }
    let startup = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Microsoft\\Windows\\Start Menu\\Programs\\Startup"));
    if let Some(lnk) = startup.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path()).find(|p| {
        p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).is_some_and(|n| n.contains("syncthing"))
    }) {
        return super::apps_enum::shell_open(&lnk.to_string_lossy(), None);
    }
    Err("Syncthing's autostart entry was not found".into())
}

#[cfg(test)]
mod tests {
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
        assert_eq!(find_lock(&root), Scan::Clear, "Syncthing's versions folder is not looked into");
        std::fs::write(root.join("deck").join("~$Deck.pptx"), "").unwrap();
        assert_eq!(find_lock(&root), Scan::Lock("Deck.pptx".into()));
        assert_eq!(find_lock(&root.join("missing")), Scan::Incomplete);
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
        let f = folder_row(&cfg, Some(&status), Some(&stats), "ME", true, None);
        assert_eq!((f.state.as_str(), f.completion, f.need_items, f.errors), ("syncing", Some(25.0), 3, 1));
        assert_eq!(f.devices, vec!["REC".to_string()]);
        assert_eq!(f.last_file.as_deref(), Some("Deck.pptx"));
        assert!(f.auto_pause && !f.locked);
        let paused = folder_row(&json!({"id": "a", "paused": true, "lastScan": null}), None, Some(&json!({"lastScan": "0001-01-01T00:00:00Z"})), "ME", false, None);
        assert_eq!((paused.state.as_str(), paused.completion, paused.last_scan), ("paused", None, None));
        assert_eq!(paused.label, "a");
        let locked = folder_row(&json!({"id": "rec-dev-outbox"}), None, None, "ME", true, None);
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
    fn auto_pause_only_resumes_what_it_paused() {
        let h = Held { file: "Deck.pptx".into(), overridden: false };
        assert_eq!(decide(Some("Deck.pptx"), false, None, Duration::ZERO), Act::Pause("Deck.pptx".into()));
        assert_eq!(decide(Some("Deck.pptx"), true, None, Duration::ZERO), Act::Nothing, "his own pause");
        assert_eq!(decide(None, true, None, SETTLE), Act::Nothing, "never resumes his pause");
        assert_eq!(decide(Some("Deck.pptx"), true, Some(&h), Duration::ZERO), Act::Nothing);
        assert_eq!(decide(Some("Other.pptx"), true, Some(&h), Duration::ZERO), Act::Note("Other.pptx".into()));
        assert_eq!(decide(Some("Deck.pptx"), false, Some(&h), Duration::ZERO), Act::Override, "he resumed it while editing");
        assert_eq!(decide(None, true, Some(&h), Duration::from_secs(2)), Act::Nothing, "still settling");
        assert_eq!(decide(None, true, Some(&h), SETTLE), Act::Resume);
        let over = Held { overridden: true, ..h.clone() };
        assert_eq!(decide(Some("Deck.pptx"), false, Some(&over), Duration::ZERO), Act::Nothing);
        assert_eq!(decide(None, false, Some(&over), Duration::ZERO), Act::Forget);
        assert_eq!(decide(None, false, Some(&h), Duration::ZERO), Act::Forget, "resumed elsewhere");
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
