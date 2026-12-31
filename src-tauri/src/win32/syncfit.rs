//! syncfit (Richard, 2026-12-09: « yes and both »): Herzbar shows syncfit's send queue and sends files through it.
//!
//! syncfit's daemon writes `%LOCALAPPDATA%\syncthing-fit\widget.json` (atomic rename, every heartbeat and on change):
//! `{v:1, heartbeatAt, staleAfterS, stopping:"<reason>"|null, peerConnected, queue:{items, bytes, oldestAt, sending}|null,
//! lastReceiptAt, lastError:{at, message}|null, sendCommand:[argv…, "--"]|null}`. Each send (copy-into) writes its own
//! `last-send.json` beside it (one writer per file, syncfit r38): `{v:1, seq, id, source, at, deadlineAt, finishedAt,
//! files, exit, queued, items, itemsOmitted, error}`, once at the start (exit null) and again at the end. Unknown
//! fields are ignored, an unknown `v` is shown as unsupported.
//!
//! Reading: a watcher thread sleeps on a directory change notification (no poll) and emits `syncfit:status` when
//! the answer changed; only widget.json and last-send.json are read (lock.tmp and `.syncfit-*.tmp` writes just wake it). Sending: `sendCommand` plus the paths, run directly (never through a shell), stdout piped; it
//! prints one JSON line `{v, exit, queued, items:[{path, state, reason}], error}`; « anything sent » is queued > 0.
//!
//! Warnings (contract with syncfit, 2026-12-23: Richard wants them in this tile, not in a second tray icon): Herzbar
//! writes `send-seen-herzbar.json` `{v:1, shown, dismissed, repairShownAt}` and syncfit's fallback icon writes
//! `send-seen-icon.json` `{v:1, shown, dismissed}`; ids are last-send.json's, both sides read both. The icon keeps
//! quiet when Herzbar showed a failed send within 20 s. `install-recovery.json` says whether syncfit needs repair;
//! only its version and phase are read, its text is never shown.
//!
//! The security boundary is ours, not the file's: argv[0] must be exactly
//! `%LOCALAPPDATA%\syncthing-fit\native\<one folder>\SyncFitDaemon.exe` and exist, and the argv must end with "--".

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

const HOME: &str = "syncthing-fit";
const DAEMON: &str = "SyncFitDaemon.exe";
const DEFAULT_STALE_S: f64 = 270.0;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Queue {
    pub items: u64,
    pub bytes: u64,
    pub oldest_at: Option<String>,
    pub sending: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub at: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub path: String,
    pub state: String,
    pub reason: Option<String>,
    /// A sentence about a file that was sent: as last saved, because it is open (kit 7).
    pub note: Option<String>,
}

/// One send's outcome: widget.json's `lastSend`, or the JSON line a send printed.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Send {
    pub seq: Option<u64>,
    /// Ties a send's start and end records together.
    pub id: Option<String>,
    pub at: Option<String>,
    /// While exit is null: past this, the send was killed (« did not finish »).
    pub deadline_at: Option<String>,
    pub finished_at: Option<String>,
    pub items_omitted: u64,
    pub source: Option<String>,
    pub files: Option<u64>,
    pub exit: Option<i64>,
    pub queued: u64,
    pub items: Vec<Item>,
    pub error: Option<String>,
    /// While it has no result: its process still runs (a send can outlive `deadlineAt` after standby).
    pub alive: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// widget.json exists (syncfit is installed on this machine).
    pub found: bool,
    /// Its `v` is one Herzbar understands.
    pub supported: bool,
    pub heartbeat_at: Option<String>,
    /// The daemon counts as not running once its heartbeat is older than this.
    pub stale_after_s: f64,
    pub stopping: bool,
    pub peer_connected: Option<bool>,
    /// null: unknown (show « unknown », never 0).
    pub queue: Option<Queue>,
    pub last_receipt_at: Option<String>,
    pub last_error: Option<Problem>,
    pub last_send: Option<Send>,
    /// sendCommand is present and passes Herzbar's checks.
    pub can_send: bool,
    /// Why sending is unavailable, when it is.
    pub send_problem: Option<String>,
    /// Sends dismissed here or on syncfit's own icon.
    pub dismissed: Vec<String>,
    pub repair: Repair,
    /// null: not known (an older syncfit, or no look yet).
    pub conflicts: Option<Conflicts>,
}

/// Files changed in two places, both copies kept (syncfit's daily look through the synced folders, kit 4).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conflicts {
    pub count: u64,
    /// false: some folder was not looked at yet, or not to its end.
    pub complete: bool,
    pub items: Vec<Conflict>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conflict {
    /// The synced folder's label.
    pub folder: String,
    /// Inside that folder.
    pub path: String,
}

/// Pure: a conflict's path inside its folder, as Windows path parts; None when it could lead out of the folder.
pub fn inside(rel: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = rel.split(['/', '\\']).collect();
    let bad = |p: &&str| p.is_empty() || *p == "." || *p == ".." || p.contains([':', '"', '*', '?', '<', '>', '|']) || p.chars().any(char::is_control);
    (!parts.iter().any(bad)).then(|| parts.iter().collect())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Repair {
    #[default]
    Fine,
    /// An install is running (it takes less than five minutes).
    Installing,
    Needed,
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

fn u(v: &Value, k: &str) -> Option<u64> {
    v.get(k).and_then(|x| x.as_u64().or_else(|| x.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)))
}

fn items_of(v: &Value) -> Vec<Item> {
    v.get("items")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|i| Some(Item { path: s(i, "path")?, state: s(i, "state").unwrap_or_default(), reason: s(i, "reason"), note: s(i, "note") }))
                // The file itself is capped at 200 KB; a shorter list here would miscount what was not sent.
                .take(2000)
                .collect()
        })
        .unwrap_or_default()
}

/// A send outcome from a `lastSend` object or a send's JSON line.
pub fn send_of(v: &Value) -> Option<Send> {
    if !v.is_object() {
        return None;
    }
    Some(Send {
        seq: u(v, "seq"),
        id: s(v, "id"),
        at: s(v, "at"),
        deadline_at: s(v, "deadlineAt"),
        finished_at: s(v, "finishedAt"),
        items_omitted: u(v, "itemsOmitted").unwrap_or(0),
        source: s(v, "source"),
        files: u(v, "files"),
        exit: v.get("exit").and_then(Value::as_i64),
        queued: u(v, "queued").unwrap_or(0),
        items: items_of(v),
        error: s(v, "error"),
        alive: false,
    })
}

/// Herzbar's own check on syncfit's sendCommand (the file is not trusted to say where the daemon lives).
pub fn check_command(cmd: &[String], local_app_data: &Path, exists: impl Fn(&Path) -> bool) -> Result<(), String> {
    if cmd.len() < 2 || cmd.last().map(String::as_str) != Some("--") {
        return Err("send-command-malformed".into());
    }
    let exe = &cmd[0];
    // Built with backslashes on purpose: the comparison is against a Windows path string.
    let root = format!("{}\\{HOME}\\native", local_app_data.to_string_lossy().trim_end_matches(['\\', '/']));
    let lower = exe.to_ascii_lowercase();
    let prefix = format!("{}\\", root.to_ascii_lowercase());
    let Some(rest) = lower.strip_prefix(&prefix) else { return Err("send-command-outside-native".into()) };
    let mut parts = rest.split('\\');
    let (Some(dir), Some(file), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err("send-command-outside-native".into());
    };
    if dir.is_empty() || dir == "." || dir == ".." || dir.contains(['/', ':']) || file != DAEMON.to_ascii_lowercase() || exe.contains('/') {
        return Err("send-command-outside-native".into());
    }
    if !exists(Path::new(exe)) {
        return Err("send-command-missing".into());
    }
    Ok(())
}

/// The status from widget.json's text (None: no file). `exists` checks argv[0] on disk.
pub fn parse_status(text: Option<&str>, last_send: Option<&str>, local_app_data: &Path, exists: impl Fn(&Path) -> bool) -> Status {
    let Some(text) = text else { return Status { stale_after_s: DEFAULT_STALE_S, ..Default::default() } };
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Status { found: true, stale_after_s: DEFAULT_STALE_S, send_problem: Some("widget-json-unreadable".into()), ..Default::default() };
    };
    if v.get("v").and_then(Value::as_u64) != Some(1) {
        return Status { found: true, stale_after_s: DEFAULT_STALE_S, send_problem: Some("widget-json-version".into()), ..Default::default() };
    }
    let queue = v.get("queue").filter(|q| q.is_object()).map(|q| Queue {
        items: u(q, "items").unwrap_or(0),
        bytes: u(q, "bytes").unwrap_or(0),
        oldest_at: s(q, "oldestAt"),
        sending: q.get("sending").and_then(Value::as_bool).unwrap_or(false),
    });
    let last_error = v.get("lastError").filter(|e| e.is_object()).and_then(|e| Some(Problem { at: s(e, "at"), message: s(e, "message")? }));
    let command: Option<Vec<String>> = v.get("sendCommand").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect());
    let check = match &command {
        Some(cmd) => check_command(cmd, local_app_data, &exists),
        None => Err(last_error.as_ref().map(|e| e.message.clone()).unwrap_or_else(|| "send-command-absent".into())),
    };
    Status {
        found: true,
        supported: true,
        heartbeat_at: s(&v, "heartbeatAt"),
        stale_after_s: v.get("staleAfterS").and_then(Value::as_f64).filter(|f| *f > 0.0).unwrap_or(DEFAULT_STALE_S),
        stopping: s(&v, "stopping").is_some_and(|why| !why.is_empty()),
        peer_connected: v.get("peerConnected").and_then(Value::as_bool),
        queue,
        last_receipt_at: s(&v, "lastReceiptAt"),
        last_error,
        last_send: last_send.and_then(|t| serde_json::from_str::<Value>(t).ok()).filter(|l| l.get("v").and_then(Value::as_u64) == Some(1)).and_then(|l| send_of(&l)),
        can_send: check.is_ok(),
        send_problem: check.err(),
        conflicts: v.get("conflicts").filter(|c| c.is_object()).map(|c| {
            let items: Vec<Conflict> = c
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|i| Some(Conflict { folder: s(i, "folder")?, path: s(i, "path").filter(|p| !p.is_empty())? })).take(200).collect())
                .unwrap_or_default();
            Conflicts { count: u(c, "count").unwrap_or(0).max(items.len() as u64), complete: c.get("complete").and_then(Value::as_bool).unwrap_or(false), items }
        }),
        ..Default::default()
    }
}

/// The result line a send printed: the last line of stdout that parses as a JSON object.
pub fn result_line(stdout: &str) -> Option<Send> {
    let v = stdout.lines().rev().filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok()).find(Value::is_object)?;
    let mut send = send_of(&v)?;
    send.items.iter_mut().for_each(printed_item);
    Some(send)
}

/// The printed line has no "reason": its "state" is the sentence the copy window shows ("Queued for rec-dev", or why the
/// file was refused), where last-send.json has a word and a reason. Both read the same from here on.
fn printed_item(item: &mut Item) {
    if item.reason.is_some() || matches!(item.state.as_str(), "" | "queued" | "preview" | "refused" | "cancelled" | "uncertain" | "skipped") {
        return;
    }
    let text = std::mem::take(&mut item.state);
    let (state, reason) = match text.as_str() {
        "Queued for rec-dev" => ("queued", None),
        "Preview complete" => ("preview", None),
        t if t.starts_with("Cancelled;") => ("cancelled", None),
        t if t.starts_with("Publication uncertain") || t.starts_with("Timed out while copying") => ("uncertain", Some(text)),
        _ => ("refused", Some(text)),
    };
    item.state = state.into();
    item.reason = reason;
}

/// What a send's outcome says to the person: Ok when anything was queued, else the most useful reason.
pub fn outcome(send: Send) -> Result<Send, String> {
    if send.queued > 0 {
        return Ok(send);
    }
    let reason = send
        .error
        .clone()
        .or_else(|| send.items.iter().find_map(|i| i.reason.clone().map(|r| format!("{}: {r}", base_name(&i.path)))))
        .unwrap_or_else(|| format!("nothing was queued (exit {})", send.exit.map(|e| e.to_string()).unwrap_or_else(|| "?".into())));
    Err(format!("syncfit: {reason}"))
}

fn base_name(p: &str) -> &str {
    p.rsplit(['\\', '/']).next().unwrap_or(p)
}

fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

fn widget_path() -> Option<PathBuf> {
    local_app_data().map(|d| d.join(HOME).join("widget.json"))
}

/// A file syncfit may be replacing just now: three tries before it counts as gone (`was_there`: one not seen before is
/// simply not there), torn or locked. Err: it is there and could not be read, which says nothing about syncfit.
fn read_settled(path: &Path, was_there: bool) -> Result<Option<String>, std::io::Error> {
    settle(was_there, || std::fs::read(path))
}

/// `read_settled` over any reader.
fn settle(was_there: bool, mut attempt_read: impl FnMut() -> std::io::Result<Vec<u8>>) -> Result<Option<String>, std::io::Error> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let read = attempt_read().map(|b| String::from_utf8_lossy(&b).into_owned());
        let settled = match &read {
            Ok(text) => serde_json::from_str::<Value>(text).is_ok(),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound && !was_there,
        };
        if settled || attempt == 3 {
            return match read {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                read => read.map(Some),
            };
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

/// A fresh read of widget.json and the small files beside it; None while one of them stays locked.
pub fn read() -> Option<Status> {
    let Some(local) = local_app_data() else { return Some(not_found()) };
    let home = local.join(HOME);
    let (widget_was, send_was) = LAST.lock().as_ref().map_or((false, false), |l| (l.found, l.last_send.is_some()));
    let text = read_settled(&home.join("widget.json"), widget_was).ok()?;
    let last = read_settled(&home.join("last-send.json"), send_was).ok()?;
    let mut status = parse_status(text.as_deref(), last.as_deref(), &local, |p| p.is_file());
    if let (Some(send), Some(v)) = (status.last_send.as_mut(), last.as_deref().and_then(|t| serde_json::from_str::<Value>(t).ok())) {
        send.alive = send.finished_at.is_none() && sender_alive(u(&v, "pid").unwrap_or(0) as u32, v.get("pidStarted").and_then(Value::as_i64).unwrap_or(0));
    }
    status.dismissed = [SEEN_OURS, SEEN_ICON].iter().filter_map(|f| seen_of(&read_small(&home.join(f))).dismissed).collect();
    status.dismissed.dedup();
    status.repair = repair_state(&home.join("install-recovery.json"));
    Some(status)
}

fn not_found() -> Status {
    parse_status(None, None, Path::new(""), |_| false)
}

const SEEN_OURS: &str = "send-seen-herzbar.json";
const SEEN_ICON: &str = "send-seen-icon.json";

/// What one side showed and what he dismissed there.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seen {
    pub shown: Option<String>,
    pub dismissed: Option<String>,
    pub repair_shown_at: Option<String>,
}

fn read_small(path: &Path) -> String {
    match std::fs::metadata(path) {
        Ok(m) if m.len() <= 4096 => std::fs::read_to_string(path).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Pure: a seen file's text; missing, unreadable, an unknown `v` or empty ids mean nothing was seen.
pub fn seen_of(text: &str) -> Seen {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or(Value::Null);
    if v.get("v").and_then(Value::as_u64) != Some(1) {
        return Seen::default();
    }
    let id = |k: &str| s(&v, k).filter(|x| !x.is_empty());
    Seen { shown: id("shown"), dismissed: id("dismissed"), repair_shown_at: id("repairShownAt") }
}

/// Pure: neither side has shown or dismissed this send, so it is due its one popup.
pub fn is_news(id: &str, ours: &Seen, icon: &Seen) -> bool {
    [ours, icon].iter().all(|x| x.shown.as_deref() != Some(id) && x.dismissed.as_deref() != Some(id))
}

/// He could see a failed send (`shown`) or a repair warning (`repair`) on the bar, or dismissed a send: noted for
/// syncfit's icon. Ok(true): this send was news.
pub fn mark_seen(shown: Option<String>, dismissed: Option<String>, repair: bool) -> Result<bool, String> {
    static WRITE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _one = WRITE.lock();
    if shown.iter().chain(&dismissed).any(|id| id.is_empty() || id.len() > 200) {
        return Err("Not a send's id".into());
    }
    let home = local_app_data().map(|d| d.join(HOME)).filter(|d| d.is_dir()).ok_or("syncfit is not installed")?;
    let path = home.join(SEEN_OURS);
    let before = seen_of(&read_small(&path));
    let news = shown.as_deref().is_some_and(|id| is_news(id, &before, &seen_of(&read_small(&home.join(SEEN_ICON)))));
    let mut next = before.clone();
    next.shown = shown.or(next.shown);
    next.dismissed = dismissed.or(next.dismissed);
    if repair {
        next.repair_shown_at = Some(chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string());
    }
    if next != before {
        let text = serde_json::json!({
            "v": 1,
            "shown": next.shown.unwrap_or_default(),
            "dismissed": next.dismissed.unwrap_or_default(),
            "repairShownAt": next.repair_shown_at.unwrap_or_default(),
        })
        .to_string();
        let tmp = home.join("send-seen-herzbar.json.tmp");
        std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| format!("could not note it for syncfit ({e})"))?;
    }
    Ok(news)
}

#[derive(serde::Deserialize)]
struct Journal {
    version: i64,
    phase: String,
}

/// Pure: what the install journal says (its bytes and the file's age). Unreadable counts as « needs repair ».
pub fn repair_of(bytes: &[u8], age: std::time::Duration) -> Repair {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match serde_json::from_slice::<Journal>(bytes) {
        Ok(j) if j.version == 2 && (j.phase == "committed" || j.phase == "recovered") => Repair::Fine,
        Ok(j) if j.version == 2 && matches!(j.phase.as_str(), "prepared" | "activation" | "handoff") && age < std::time::Duration::from_secs(300) => Repair::Installing,
        _ => Repair::Needed,
    }
}

/// The install journal (over 1 MB), parsed again only when it changed or while it is not fine.
fn repair_state(path: &Path) -> Repair {
    static FINE: parking_lot::Mutex<Option<(std::time::SystemTime, u64)>> = parking_lot::Mutex::new(None);
    // A journal being replaced can be missing or locked for a moment: three tries before it counts as unreadable.
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Repair::Fine,
            Err(_) => continue,
        };
        if meta.len() > 8 * 1024 * 1024 {
            return Repair::Needed;
        }
        let Ok(written) = meta.modified() else { continue };
        let stamp = (written, meta.len());
        if *FINE.lock() == Some(stamp) {
            return Repair::Fine;
        }
        let Ok(bytes) = std::fs::read(path) else { continue };
        // A clock step can put the file slightly ahead of now: that is new, not old.
        let state = repair_of(&bytes, written.elapsed().unwrap_or_default());
        if state == Repair::Needed && attempt < 2 {
            continue;
        }
        if state == Repair::Fine {
            *FINE.lock() = Some(stamp);
        }
        return state;
    }
    Repair::Needed
}

/// The send's own process still runs: number and start time (.NET ticks, UTC) together name one process.
#[cfg(windows)]
fn sender_alive(pid: u32, started_ticks: i64) -> bool {
    use windows::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
    use windows::Win32::System::Threading::{GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return false;
    }
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0u32;
        let (mut created, mut a, mut b, mut c) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let ok = GetExitCodeProcess(h, &mut code).is_ok()
            && code == STILL_ACTIVE.0 as u32
            && GetProcessTimes(h, &mut created, &mut a, &mut b, &mut c).is_ok()
            && same_start(((created.dwHighDateTime as i64) << 32) | created.dwLowDateTime as i64, started_ticks);
        let _ = CloseHandle(h);
        ok
    }
}

#[cfg(not(windows))]
fn sender_alive(_pid: u32, _started_ticks: i64) -> bool {
    false
}

/// Pure: a FILETIME (100 ns since 1601) and .NET ticks (100 ns since year 1) name the same moment, to a tenth of a second.
pub fn same_start(filetime: i64, net_ticks: i64) -> bool {
    (filetime + 504_911_232_000_000_000 - net_ticks).abs() < 1_000_000
}

static LAST: parking_lot::Mutex<Option<Status>> = parking_lot::Mutex::new(None);

/// The watcher's last read, else a fresh one.
pub fn current() -> Status {
    let last = LAST.lock().clone();
    last.or_else(read).unwrap_or_else(not_found)
}

/// Send files through syncfit's own headless enqueue. Re-reads widget.json and re-checks argv[0] every time.
#[cfg(windows)]
pub fn send(paths: &[String]) -> Result<Send, String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;

    if paths.is_empty() {
        return Err("Nothing to send".into());
    }
    let local = local_app_data().ok_or("LOCALAPPDATA is not set")?;
    let text = widget_path()
        .and_then(|p| read_settled(&p, true).transpose())
        .ok_or("syncfit is not installed (no widget.json)")?
        .map_err(|e| format!("syncfit's widget.json could not be read ({e})"))?;
    let v: Value = serde_json::from_str(&text).map_err(|_| "syncfit's widget.json is unreadable".to_string())?;
    if v.get("v").and_then(Value::as_u64) != Some(1) {
        return Err("syncfit's widget.json is a newer version than this Herzbar understands".into());
    }
    let cmd: Vec<String> = v
        .get("sendCommand")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .ok_or_else(|| {
            let why = v.get("lastError").and_then(|e| e.get("message")).and_then(Value::as_str).unwrap_or("no send command");
            format!("syncfit can't take files right now ({why})")
        })?;
    check_command(&cmd, &local, |p| p.is_file()).map_err(|e| format!("Herzbar refused syncfit's send command ({e})"))?;

    // A GUI-subsystem exe: run it directly with stdout piped and wait for it to end (syncfit, 2026-12-09).
    let mut child = Command::new(&cmd[0])
        .args(&cmd[1..])
        .args(paths)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| format!("syncfit could not start ({e})"))?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let mut stderr = child.stderr.take().ok_or("no stderr")?;
    let err_reader = std::thread::spawn(move || {
        let mut sink = String::new();
        let _ = stderr.read_to_string(&mut sink);
        sink
    });
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = String::new();
        let _ = stdout.read_to_string(&mut out);
        let _ = tx.send(out);
    });
    // syncfit gives a Herzbar send (-Source lucent) a 15 min budget and ends it itself (deadlineAt in last-send.json):
    // wait a little longer than that, never kill it. Its tile shows progress meanwhile.
    let out = match rx.recv_timeout(std::time::Duration::from_secs(16 * 60)) {
        Ok(out) => out,
        Err(_) => return Err("syncfit has not finished after 16 minutes; its tile shows the outcome".into()),
    };
    let status = child.wait().ok();
    let err = err_reader.join().unwrap_or_default();
    crate::diagnostics::action("syncfit", &format!("send {} paths: exit {:?}", paths.len(), status.and_then(|s| s.code())));
    match result_line(&out) {
        Some(send) => outcome(send),
        None => Err(format!(
            "syncfit gave no result (exit {}){}",
            status.and_then(|s| s.code()).map(|c| c.to_string()).unwrap_or_else(|| "?".into()),
            err.lines().next().map(|l| format!(": {}", l.chars().take(160).collect::<String>())).unwrap_or_default()
        )),
    }
}

/// The watcher: waits on a change notification for syncfit's folder, re-reads widget.json and emits
/// `syncfit:status` when the answer changed. Without the folder it looks again every 10 min (syncfit not installed).
#[cfg(windows)]
pub fn start(app: tauri::AppHandle) {
    use tauri::Emitter;
    use windows::Win32::Foundation::WAIT_FAILED;
    use windows::Win32::Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FindCloseChangeNotification, FindFirstChangeNotificationW,
        FindNextChangeNotification,
    };
    use windows::Win32::System::Threading::WaitForSingleObject;
    use windows::core::PCWSTR;

    // False: locked by another program, so the last answer stays and it looks again soon.
    let publish = move |app: &tauri::AppHandle| {
        let Some(now) = read() else { return false };
        let changed = {
            let mut last = LAST.lock();
            let changed = last.as_ref() != Some(&now);
            *last = Some(now.clone());
            changed
        };
        if changed {
            let _ = app.emit("syncfit:status", &now);
        }
        true
    };
    let _ = std::thread::Builder::new().name("lucent-syncfit".into()).spawn(move || loop {
        let mut read_ok = publish(&app);
        let Some(dir) = local_app_data().map(|d| d.join(HOME)).filter(|d| d.is_dir()) else {
            std::thread::sleep(std::time::Duration::from_secs(600));
            continue;
        };
        let wdir = super::wide(&dir.to_string_lossy());
        let Ok(handle) = (unsafe { FindFirstChangeNotificationW(PCWSTR(wdir.as_ptr()), false, FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME) }) else {
            std::thread::sleep(std::time::Duration::from_secs(600));
            continue;
        };
        loop {
            // A 10 min ceiling re-reads anyway (a missed notification, the folder replaced). Sooner while an install or
            // a send runs: both can end without another write.
            let pending = LAST.lock().as_ref().is_some_and(|x| x.repair == Repair::Installing || x.last_send.as_ref().is_some_and(|l| l.alive));
            let wait = if !read_ok { 5_000 } else if pending { 30_000 } else { 600_000 };
            let woke = unsafe { WaitForSingleObject(handle, wait) };
            if woke == WAIT_FAILED {
                break;
            }
            // The rename lands with its lock file: let the burst settle.
            std::thread::sleep(std::time::Duration::from_millis(200));
            read_ok = publish(&app);
            if !dir.is_dir() || unsafe { FindNextChangeNotification(handle) }.is_err() {
                break;
            }
        }
        unsafe {
            let _ = FindCloseChangeNotification(handle);
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &str = "C:\\Users\\r\\AppData\\Local";

    fn exe(dir: &str) -> String {
        format!("{LOCAL}\\syncthing-fit\\native\\{dir}\\SyncFitDaemon.exe")
    }

    fn cmd(argv0: &str) -> Vec<String> {
        vec![argv0.into(), "copy-into".into(), "-Yes".into(), "-Json".into(), "--".into()]
    }

    #[test]
    fn only_the_daemon_in_syncfits_native_folder_may_run() {
        let local = Path::new(LOCAL);
        let yes = |_: &Path| true;
        assert_eq!(check_command(&cmd(&exe("r37-abc")), local, yes), Ok(()));
        // Case differs, still the same Windows path.
        assert_eq!(check_command(&cmd(&exe("r37").to_uppercase()), local, yes), Ok(()));
        for bad in [
            exe(".."),
            exe("a\\b"),
            format!("{LOCAL}\\syncthing-fit\\native\\SyncFitDaemon.exe"),
            format!("{LOCAL}\\syncthing-fit\\native\\r37\\calc.exe"),
            format!("{LOCAL}\\syncthing-fit\\native\\r37/../x\\SyncFitDaemon.exe"),
            "C:\\Windows\\System32\\cmd.exe".into(),
            format!("{LOCAL}\\syncthing-fit-evil\\native\\r37\\SyncFitDaemon.exe"),
        ] {
            assert!(check_command(&cmd(&bad), local, yes).is_err(), "{bad}");
        }
        assert_eq!(check_command(&cmd(&exe("r37")), local, |_| false), Err("send-command-missing".into()));
        let mut no_dashes = cmd(&exe("r37"));
        no_dashes.pop();
        assert!(check_command(&no_dashes, local, yes).is_err());
    }

    #[test]
    fn widget_json_reads_with_unknowns_and_nulls() {
        let local = Path::new(LOCAL);
        let text = format!(
            r#"{{"v":1,"heartbeatAt":"2026-12-09T21:00:00Z","staleAfterS":510,"stopping":null,"peerConnected":true,"queue":null,
            "lastReceiptAt":null,"lastError":{{"at":"x","message":"queue-listing-timeout"}},"future":42,
            "sendCommand":{}}}"#,
            serde_json::to_string(&cmd(&exe("r37"))).unwrap()
        );
        let last = r#"{"v":1,"seq":7,"id":"s1","source":"explorer","at":"t","deadlineAt":"d","finishedAt":"f","files":2,"exit":3,"queued":1,"items":[{"path":"C:\\a.txt","state":"queued","reason":null,"note":"sent as last saved at 14:02; it is open in Excel"},{"path":"C:\\b","state":"refused","reason":"send-folder-over-limit"}],"itemsOmitted":0,"error":null}"#;
        let s = parse_status(Some(&text), Some(last), local, |_| true);
        assert!(s.found && s.supported && s.can_send && s.peer_connected == Some(true));
        assert_eq!(s.queue, None);
        assert_eq!(s.stale_after_s, 510.0);
        let last = s.last_send.unwrap();
        assert_eq!((last.seq, last.queued, last.items.len(), last.id.as_deref()), (Some(7), 1, 2, Some("s1")));
        assert_eq!(last.items[1].reason.as_deref(), Some("send-folder-over-limit"));
        assert_eq!(last.items[0].note.as_deref(), Some("sent as last saved at 14:02; it is open in Excel"));
        assert_eq!(last.items[1].note, None);

        let off = parse_status(Some(r#"{"v":1,"sendCommand":null,"lastError":{"at":"x","message":"transfer-folders-unresolved"}}"#), None, local, |_| true);
        assert!(!off.can_send);
        assert_eq!(off.send_problem.as_deref(), Some("transfer-folders-unresolved"));
        assert!(!parse_status(Some(r#"{"v":2}"#), None, local, |_| true).supported);
        assert!(!parse_status(None, None, local, |_| true).found);
    }

    /// Build 236: a widget.json another program held for a moment read as « syncfit is not installed ».
    #[test]
    fn a_file_that_cannot_be_read_is_not_a_missing_one() {
        let dir = std::env::temp_dir().join(format!("herzbar-syncfit-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("locked.json")).unwrap();
        // A folder in its place: there, but not readable, on every system.
        assert!(read_settled(&dir.join("locked.json"), true).is_err());
        assert!(matches!(read_settled(&dir.join("none.json"), true), Ok(None)));
        // Torn at first, whole a moment later.
        let mut reads = vec![&b"{\"v\":1}"[..], &b"{\"v\":"[..]];
        assert_eq!(settle(true, || Ok(reads.pop().unwrap().to_vec())).unwrap().as_deref(), Some("{\"v\":1}"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stopping_is_a_reason_or_null() {
        // syncfit CONTRACT.md: "stopping": null | "<reason>".
        let read = |v: &str| parse_status(Some(&format!(r#"{{"v":1,"stopping":{v}}}"#)), None, Path::new(LOCAL), |_| true).stopping;
        assert!(read(r#""update""#));
        assert!(!read("null"));
    }

    #[test]
    fn conflicts_read_and_stay_inside_their_folder() {
        let read = |c: &str| parse_status(Some(&format!(r#"{{"v":1,"conflicts":{c}}}"#)), None, Path::new(LOCAL), |_| true).conflicts;
        assert_eq!(read("null"), None);
        assert_eq!(read(r#"{"count":0,"checkedAt":"t","complete":false,"items":[]}"#), Some(Conflicts::default()));
        let two = read(r#"{"count":12,"checkedAt":"t","complete":true,"items":[{"folder":"MKTG 1010","path":"a/b.txt"},{"folder":"x"}]}"#).unwrap();
        assert_eq!((two.count, two.complete, two.items.len()), (12, true, 1));
        assert_eq!(inside("a/b\\c d.txt"), Some(["a", "b", "c d.txt"].iter().collect()));
        for bad in ["", "../x", "a/../../x", "/etc", "C:\\x", "\\\\host\\x", "a\" /root,c"] {
            assert_eq!(inside(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_failed_send_gets_one_popup_between_the_two_sides() {
        let ours = seen_of(r#"{"v":1,"shown":"a","dismissed":"","repairShownAt":""}"#);
        let icon = seen_of("\u{feff}{\"v\":1,\"shown\":\"b\",\"dismissed\":\"c\"}");
        assert_eq!(ours, Seen { shown: Some("a".into()), ..Default::default() });
        for (id, news) in [("a", false), ("b", false), ("c", false), ("d", true)] {
            assert_eq!(is_news(id, &ours, &icon), news, "{id}");
        }
        // Missing, torn or a newer version: nothing was seen.
        for text in ["", "{", r#"{"v":2,"shown":"a"}"#] {
            assert_eq!(seen_of(text), Seen::default());
        }
    }

    #[test]
    fn the_install_journal_says_when_repair_is_needed() {
        let j = |phase: &str| format!(r#"{{"version":2,"original":"AAAA","phase":"{phase}"}}"#).into_bytes();
        let (new, old) = (std::time::Duration::from_secs(20), std::time::Duration::from_secs(301));
        for phase in ["committed", "recovered"] {
            assert_eq!(repair_of(&j(phase), old), Repair::Fine);
        }
        for phase in ["prepared", "activation", "handoff"] {
            assert_eq!(repair_of(&j(phase), new), Repair::Installing);
            assert_eq!(repair_of(&j(phase), old), Repair::Needed);
        }
        assert_eq!(repair_of(&j("recovery-required"), new), Repair::Needed);
        assert_eq!(repair_of(b"{", new), Repair::Needed);
        assert_eq!(repair_of(br#"{"version":3,"phase":"committed"}"#, new), Repair::Needed);
        let bom = [&[0xEF, 0xBB, 0xBF][..], &j("committed")].concat();
        assert_eq!(repair_of(&bom, new), Repair::Fine);
    }

    #[test]
    fn dotnet_and_windows_times_name_the_same_moment() {
        // 1970-01-01: FILETIME 116444736000000000, .NET ticks 621355968000000000.
        assert!(same_start(116_444_736_000_000_000, 621_355_968_000_000_000));
        assert!(!same_start(116_444_736_000_000_000, 621_355_968_010_000_000));
    }

    #[test]
    fn a_send_counts_as_sent_only_when_something_was_queued() {
        // The lines syncfit really prints: no "reason", the sentence is in "state".
        let out = concat!(
            "starting\n",
            r#"{"v":1,"exit":0,"queued":1,"items":[{"path":"C:\\f\\model.xlsx","state":"Queued for rec-dev","note":"sent as last saved at 05:07; it is open in Excel"}],"error":null}"#,
            "\n"
        );
        let sent = outcome(result_line(out).unwrap()).unwrap();
        assert_eq!((sent.queued, sent.items[0].state.as_str(), sent.items[0].reason.as_deref()), (1, "queued", None));
        assert_eq!(sent.items[0].note.as_deref(), Some("sent as last saved at 05:07; it is open in Excel"));
        let refused = r#"{"v":1,"exit":1,"queued":0,"items":[{"path":"C:\\f\\old.xls","state":"it is open in Excel; save and close it, then send it again"}],"error":null}"#;
        assert_eq!(outcome(result_line(refused).unwrap()), Err("syncfit: old.xls: it is open in Excel; save and close it, then send it again".into()));
        let code = r#"{"v":1,"exit":1,"queued":0,"items":[{"path":"C:\\dir\\big.iso","state":"send-folder-over-limit"}],"error":null}"#;
        assert_eq!(outcome(result_line(code).unwrap()), Err("syncfit: big.iso: send-folder-over-limit".into()));
        // Some sent, some not: each file keeps its own outcome.
        let mixed = r#"{"v":1,"exit":4,"queued":1,"items":[{"path":"C:\\a","state":"Queued for rec-dev"},{"path":"C:\\b","state":"busy"},{"path":"C:\\c","state":"Publication uncertain; retained for reconciliation."}],"error":null}"#;
        let items = outcome(result_line(mixed).unwrap()).unwrap().items;
        assert_eq!(items.iter().map(|i| i.state.as_str()).collect::<Vec<_>>(), ["queued", "refused", "uncertain"]);
        assert_eq!(items[1].reason.as_deref(), Some("busy"));
        // An item in last-send.json's own shape stays as it is.
        let word = r#"{"v":1,"exit":1,"queued":0,"items":[{"path":"C:\\a","state":"refused","reason":"busy"}],"error":null}"#;
        let item = result_line(word).unwrap().items.remove(0);
        assert_eq!((item.state.as_str(), item.reason.as_deref()), ("refused", Some("busy")));
        // Exit 0 with nothing queued is still not a send.
        assert!(outcome(result_line(r#"{"v":1,"exit":0,"queued":0,"items":[],"error":null}"#).unwrap()).is_err());
        assert_eq!(result_line("no json here"), None);
    }
}
