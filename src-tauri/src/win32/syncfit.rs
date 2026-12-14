//! syncfit (Richard, 2026-12-09: « yes and both »): Herzbar shows syncfit's send queue and sends files through it.
//!
//! syncfit's daemon writes `%LOCALAPPDATA%\syncthing-fit\widget.json` (atomic rename, every heartbeat and on change):
//! `{v:1, heartbeatAt, staleAfterS, stopping, peerConnected, queue:{items, bytes, oldestAt, sending}|null,
//! lastReceiptAt, lastError:{at, message}|null, sendCommand:[argv…, "--"]|null}`. Each send (copy-into) writes its own
//! `last-send.json` beside it (one writer per file, syncfit r38): `{v:1, seq, id, source, at, deadlineAt, finishedAt,
//! files, exit, queued, items, itemsOmitted, error}`, once at the start (exit null) and again at the end. Unknown
//! fields are ignored, an unknown `v` is shown as unsupported.
//!
//! Reading: a watcher thread sleeps on a directory change notification (no poll) and emits `syncfit:status` when
//! the answer changed; only widget.json and last-send.json are read (lock.tmp and `.syncfit-*.tmp` writes just wake it). Sending: `sendCommand` plus the paths, run directly (never through a shell), stdout piped; it
//! prints one JSON line `{v, exit, queued, items:[{path, state, reason}], error}`; « anything sent » is queued > 0.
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
                .filter_map(|i| Some(Item { path: s(i, "path")?, state: s(i, "state").unwrap_or_default(), reason: s(i, "reason") }))
                .take(50)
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
        stopping: v.get("stopping").and_then(Value::as_bool).unwrap_or(false),
        peer_connected: v.get("peerConnected").and_then(Value::as_bool),
        queue,
        last_receipt_at: s(&v, "lastReceiptAt"),
        last_error,
        last_send: last_send.and_then(|t| serde_json::from_str::<Value>(t).ok()).filter(|l| l.get("v").and_then(Value::as_u64) == Some(1)).and_then(|l| send_of(&l)),
        can_send: check.is_ok(),
        send_problem: check.err(),
    }
}

/// The result line a send printed: the last line of stdout that parses as a JSON object.
pub fn result_line(stdout: &str) -> Option<Send> {
    stdout.lines().rev().filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok()).find(Value::is_object).and_then(|v| send_of(&v))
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

/// A fresh read of widget.json.
pub fn read() -> Status {
    let Some(local) = local_app_data() else { return parse_status(None, None, Path::new(""), |_| false) };
    let text = widget_path().and_then(|p| std::fs::read_to_string(p).ok());
    let last = std::fs::read_to_string(local.join(HOME).join("last-send.json")).ok();
    parse_status(text.as_deref(), last.as_deref(), &local, |p| p.is_file())
}

static LAST: parking_lot::Mutex<Option<Status>> = parking_lot::Mutex::new(None);

/// The watcher's last read, else a fresh one.
pub fn current() -> Status {
    LAST.lock().clone().unwrap_or_else(read)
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
    let text = widget_path().and_then(|p| std::fs::read_to_string(p).ok()).ok_or("syncfit is not installed (no widget.json)")?;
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

    let publish = move |app: &tauri::AppHandle| {
        let now = read();
        let changed = {
            let mut last = LAST.lock();
            let changed = last.as_ref() != Some(&now);
            *last = Some(now.clone());
            changed
        };
        if changed {
            let _ = app.emit("syncfit:status", &now);
        }
    };
    let _ = std::thread::Builder::new().name("lucent-syncfit".into()).spawn(move || loop {
        publish(&app);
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
            // A 10 min ceiling re-reads anyway (a missed notification, the folder replaced).
            let woke = unsafe { WaitForSingleObject(handle, 600_000) };
            if woke == WAIT_FAILED {
                break;
            }
            // The rename lands with its lock file: let the burst settle.
            std::thread::sleep(std::time::Duration::from_millis(200));
            publish(&app);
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
            r#"{{"v":1,"heartbeatAt":"2026-12-09T21:00:00Z","staleAfterS":510,"stopping":false,"peerConnected":true,"queue":null,
            "lastReceiptAt":null,"lastError":{{"at":"x","message":"queue-listing-timeout"}},"future":42,
            "sendCommand":{}}}"#,
            serde_json::to_string(&cmd(&exe("r37"))).unwrap()
        );
        let last = r#"{"v":1,"seq":7,"id":"s1","source":"explorer","at":"t","deadlineAt":"d","finishedAt":"f","files":2,"exit":3,"queued":1,"items":[{"path":"C:\\a.txt","state":"queued","reason":null},{"path":"C:\\b","state":"refused","reason":"send-folder-over-limit"}],"itemsOmitted":0,"error":null}"#;
        let s = parse_status(Some(&text), Some(last), local, |_| true);
        assert!(s.found && s.supported && s.can_send && s.peer_connected == Some(true));
        assert_eq!(s.queue, None);
        assert_eq!(s.stale_after_s, 510.0);
        let last = s.last_send.unwrap();
        assert_eq!((last.seq, last.queued, last.items.len(), last.id.as_deref()), (Some(7), 1, 2, Some("s1")));
        assert_eq!(last.items[1].reason.as_deref(), Some("send-folder-over-limit"));

        let off = parse_status(Some(r#"{"v":1,"sendCommand":null,"lastError":{"at":"x","message":"transfer-folders-unresolved"}}"#), None, local, |_| true);
        assert!(!off.can_send);
        assert_eq!(off.send_problem.as_deref(), Some("transfer-folders-unresolved"));
        assert!(!parse_status(Some(r#"{"v":2}"#), None, local, |_| true).supported);
        assert!(!parse_status(None, None, local, |_| true).found);
    }

    #[test]
    fn a_send_counts_as_sent_only_when_something_was_queued() {
        let out = "starting\n{\"v\":1,\"exit\":3,\"queued\":1,\"items\":[{\"path\":\"C:\\\\a\",\"state\":\"queued\"}],\"error\":null}\n";
        assert_eq!(outcome(result_line(out).unwrap()).unwrap().queued, 1);
        let refused = r#"{"v":1,"exit":1,"queued":0,"items":[{"path":"C:\\dir\\big.iso","state":"refused","reason":"send-folder-over-limit"}],"error":null}"#;
        assert_eq!(outcome(result_line(refused).unwrap()), Err("syncfit: big.iso: send-folder-over-limit".into()));
        // Exit 0 with nothing queued is still not a send.
        assert!(outcome(result_line(r#"{"v":1,"exit":0,"queued":0,"items":[],"error":null}"#).unwrap()).is_err());
        assert_eq!(result_line("no json here"), None);
    }
}
