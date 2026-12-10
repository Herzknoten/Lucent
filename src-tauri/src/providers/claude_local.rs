//! Claude sessions on THIS PC (Richard, 2026-12-09: « I have obviously two sessions running yet it only shows one
//! dot »). The status endpoint only sees rec-dev; a session on the laptop was invisible. Claude Code keeps one file per
//! running session in `~/.claude/sessions/<pid>.json` (pid, sessionId, cwd, name, status busy|idle|waiting,
//! statusUpdatedAt, bridgeSessionId); a session counts while its process is alive. Same shape as claude-status.

use serde_json::{Value, json};
use std::path::PathBuf;

/// A finished session keeps its green dot this long, like claude-status.
const DONE_FRESH_MS: i64 = 30 * 60 * 1000;
/// Idle sessions untouched this long are left out, like claude-status (Richard, 2026-12-09: old sessions cluttered it).
const RECENT_MS: i64 = 24 * 3600 * 1000;

/// Claude's placeholder names before a session has a real title (`bridge-cse-…`, `general-4f`).
fn placeholder(name: &str) -> bool {
    if name.starts_with("bridge-cse-") {
        return true;
    }
    match name.rsplit_once('-') {
        Some((head, tail)) => !head.is_empty() && tail.len() == 2 && tail.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        None => false,
    }
}

fn project(cwd: &str) -> String {
    let base = cwd.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("");
    if base.starts_with("bridge-cse_") { "remote".into() } else { base.to_string() }
}

/// One session file -> the widget's session, or None when its process is gone or the file is not a session.
pub fn entry(meta: &Value, now_ms: i64, alive: impl Fn(u32, Option<i64>) -> bool) -> Option<Value> {
    let pid = u32::try_from(meta.get("pid")?.as_i64()?).ok()?;
    if !alive(pid, meta.get("startedAt").and_then(Value::as_i64)) {
        return None;
    }
    let id = meta.get("sessionId")?.as_str()?.to_string();
    let updated = meta.get("statusUpdatedAt").or_else(|| meta.get("updatedAt")).and_then(Value::as_i64).unwrap_or(0);
    let idle_ms = (now_ms - updated).max(0);
    let state = match meta.get("status").and_then(Value::as_str) {
        Some("busy") => "working",
        Some("waiting") => "waiting",
        _ if idle_ms <= DONE_FRESH_MS => "done",
        _ if idle_ms > RECENT_MS => return None,
        _ => "idle",
    };
    let cwd = meta.get("cwd").and_then(Value::as_str).unwrap_or("");
    let name = meta.get("name").and_then(Value::as_str).unwrap_or("");
    let title = if name.is_empty() || placeholder(name) { format!("{} session", project(cwd)) } else { name.to_string() };
    let url = meta
        .get("bridgeSessionId")
        .and_then(Value::as_str)
        .filter(|b| b.starts_with("session_") && b.len() > 8 && b[8..].bytes().all(|c| c.is_ascii_alphanumeric()))
        .map(|b| format!("https://claude.ai/code/{b}"));
    Some(json!({
        "id": id,
        "title": title,
        "project": project(cwd),
        "state": state,
        "since": null,
        "idleS": idle_ms / 1000,
        "url": url,
        "local": true,
    }))
}

/// Every Claude config folder's `sessions`: `~/.claude` and the other accounts' `~/.claude-<name>` (each used through
/// CLAUDE_CONFIG_DIR in its own shell, which Lucent does not see), plus CLAUDE_CONFIG_DIR if Lucent has one.
fn sessions_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        out.push(PathBuf::from(dir).join("sessions"));
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        if let Ok(read) = std::fs::read_dir(&home) {
            for e in read.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if (name == ".claude" || name.starts_with(".claude-")) && e.path().join("sessions").is_dir() {
                    let dir = e.path().join("sessions");
                    if !out.contains(&dir) {
                        out.push(dir);
                    }
                }
            }
        }
    }
    out
}

/// The process is running AND is the session's own: a pid reused by a newer process (a session that crashed and
/// left its file) started after the session did, so it does not count.
#[cfg(windows)]
fn alive(pid: u32, started_at_ms: Option<i64>) -> bool {
    use windows::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
    use windows::Win32::System::Threading::{GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0u32;
        let mut ok = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let started = started_at_ms.filter(|_| ok);
        if let Some(started) = started {
            let (mut created, mut a, mut b, mut c) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetProcessTimes(h, &mut created, &mut a, &mut b, &mut c).is_ok() {
                // FILETIME: 100 ns ticks since 1601-01-01.
                let ticks = ((created.dwHighDateTime as i64) << 32) | created.dwLowDateTime as i64;
                let created_ms = ticks / 10_000 - 11_644_473_600_000;
                ok = !reused(created_ms, started);
            }
        }
        let _ = CloseHandle(h);
        ok
    }
}

/// A process created more than a minute after the session started is not that session's.
fn reused(created_ms: i64, started_at_ms: i64) -> bool {
    created_ms > started_at_ms + 60_000
}

#[cfg(not(windows))]
fn alive(pid: u32, _started_at_ms: Option<i64>) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

/// Every live Claude Code session on this PC (empty when Claude Code is not used here).
pub fn sessions() -> Vec<Value> {
    let now = chrono::Utc::now().timestamp_millis();
    let mut out: Vec<Value> = Vec::new();
    for dir in sessions_dirs() {
        let Ok(read) = std::fs::read_dir(dir) else { continue };
        for s in read
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
            .filter_map(|meta| entry(&meta, now, alive))
        {
            if !out.iter().any(|o| o.get("id") == s.get("id")) {
                out.push(s);
            }
        }
    }
    out
}

/// The widget's list: rec-dev's sessions (if the endpoint answered) plus this PC's, waiting first, then working,
/// finished, idle; most recent first within each.
pub fn merge(remote: Option<&Value>, local: Vec<Value>) -> Vec<Value> {
    let mut all: Vec<Value> = remote.and_then(|r| r.get("sessions")).and_then(Value::as_array).cloned().unwrap_or_default();
    for s in local {
        if !all.iter().any(|r| r.get("id") == s.get("id")) {
            all.push(s);
        }
    }
    let rank = |s: &Value| match s.get("state").and_then(Value::as_str) {
        Some("waiting") => 0,
        Some("working") => 1,
        Some("done") => 2,
        _ => 3,
    };
    all.sort_by_key(|s| (rank(s), s.get("idleS").and_then(Value::as_i64).unwrap_or(i64::MAX)));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_busy_laptop_session_is_a_working_dot_and_a_dead_one_is_dropped() {
        let now = 1_800_000_000_000;
        let meta = json!({"pid": 42, "sessionId": "abc", "cwd": "C:\\Users\\rich\\lucent", "name": "Installation message",
            "status": "busy", "statusUpdatedAt": now - 5_000, "bridgeSessionId": "session_01L44FJDH"});
        let s = entry(&meta, now, |_, _| true).unwrap();
        assert_eq!(s["state"], "working");
        assert_eq!(s["title"], "Installation message");
        assert_eq!(s["project"], "lucent");
        assert_eq!(s["url"], "https://claude.ai/code/session_01L44FJDH");
        assert!(entry(&meta, now, |_, _| false).is_none());
        let idle = json!({"pid": 7, "sessionId": "x", "cwd": "/home/rich/general", "name": "general-4f", "status": "idle", "statusUpdatedAt": now - 10 * 60_000});
        let s = entry(&idle, now, |_, _| true).unwrap();
        assert_eq!(s["state"], "done");
        assert_eq!(s["title"], "general session");
        let old = json!({"pid": 7, "sessionId": "y", "status": "idle", "statusUpdatedAt": now - 2 * 3600_000});
        assert_eq!(entry(&old, now, |_, _| true).unwrap()["state"], "idle");
        let stale = json!({"pid": 7, "sessionId": "z", "status": "idle", "statusUpdatedAt": now - 25 * 3600_000});
        assert!(entry(&stale, now, |_, _| true).is_none());
    }

    #[test]
    fn a_pid_reused_after_the_session_started_is_not_the_session() {
        let started = 1_800_000_000_000;
        assert!(!reused(started - 300, started));
        assert!(!reused(started + 30_000, started));
        assert!(reused(started + 3_600_000, started));
    }

    #[test]
    fn merge_keeps_both_hosts_and_orders_by_state() {
        let remote = json!({"sessions": [{"id": "r", "state": "done", "idleS": 5}]});
        let local = vec![json!({"id": "l", "state": "working", "idleS": 1}), json!({"id": "r", "state": "idle", "idleS": 9})];
        let ids: Vec<_> = merge(Some(&remote), local).iter().map(|s| s["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(ids, ["l", "r"]);
    }
}

// ---------------------------------------------------------------------------------------------
// Live updates (Richard, 2026-12-10: « pulsing dots have a very strong lag of up to 10 seconds »): the dots were polled
// every 20 s. Now this PC's session folders are watched (a change wakes the reader at once, plus a 3 s rescan for
// sessions whose process died and for « finished » turning idle), and rec-dev's endpoint is long-polled (it answers
// within half a second of a change). Each change is pushed to the tile as `claude:sessions`.

static LOCAL: parking_lot::Mutex<Vec<Value>> = parking_lot::Mutex::new(Vec::new());
static REMOTE: parking_lot::Mutex<Option<Value>> = parking_lot::Mutex::new(None);
static REMOTE_ERROR: parking_lot::Mutex<Option<String>> = parking_lot::Mutex::new(None);
static SHOWN: parking_lot::Mutex<Option<String>> = parking_lot::Mutex::new(None);

/// What the dots show (idle seconds tick and do not count).
pub fn signature(sessions: &[Value], remote_error: Option<&str>) -> String {
    let parts: Vec<String> = sessions.iter().map(|s| format!("{}|{}|{}", s["id"], s["state"], s["title"])).collect();
    format!("{}#{}", parts.join(";"), remote_error.unwrap_or(""))
}

/// The merged list as the `claude_sessions` command answers it.
pub fn snapshot() -> Value {
    let remote = REMOTE.lock().clone();
    let error = REMOTE_ERROR.lock().clone();
    let sessions = merge(remote.as_ref(), LOCAL.lock().clone());
    json!({ "sessions": sessions, "generatedAt": chrono::Utc::now().to_rfc3339(), "remoteError": error })
}

fn publish(app: &tauri::AppHandle) {
    use tauri::Emitter;
    let snap = snapshot();
    let sig = signature(snap["sessions"].as_array().map(Vec::as_slice).unwrap_or(&[]), snap["remoteError"].as_str());
    let changed = {
        let mut shown = SHOWN.lock();
        let changed = shown.as_deref() != Some(sig.as_str());
        *shown = Some(sig);
        changed
    };
    if changed {
        let _ = app.emit("claude:sessions", &snap);
    }
}

/// Start both watchers (once, at startup).
pub fn start(app: tauri::AppHandle) {
    let local_app = app.clone();
    let _ = std::thread::Builder::new().name("lucent-claude-local".into()).spawn(move || watch_local(local_app));
    tauri::async_runtime::spawn(async move { poll_remote(app).await });
}

#[cfg(windows)]
fn watch_local(app: tauri::AppHandle) {
    use windows::Win32::Foundation::{HANDLE, WAIT_FAILED};
    use windows::Win32::Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FindCloseChangeNotification, FindFirstChangeNotificationW,
        FindNextChangeNotification,
    };
    use windows::Win32::System::Threading::WaitForMultipleObjects;
    use windows::core::PCWSTR;
    loop {
        // The account folders are listed again each minute (a new .claude-<name>).
        let handles: Vec<HANDLE> = sessions_dirs()
            .iter()
            .filter(|d| d.is_dir())
            .filter_map(|d| {
                let wide: Vec<u16> = d.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
                unsafe { FindFirstChangeNotificationW(PCWSTR(wide.as_ptr()), false, FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME) }.ok()
            })
            .collect();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            *LOCAL.lock() = sessions();
            publish(&app);
            if std::time::Instant::now() >= until {
                break;
            }
            if handles.is_empty() {
                std::thread::sleep(std::time::Duration::from_secs(3));
                continue;
            }
            let woke = unsafe { WaitForMultipleObjects(&handles, false, 3000) };
            if woke == WAIT_FAILED {
                std::thread::sleep(std::time::Duration::from_secs(3));
                break;
            }
            // A write lands as a burst: let it settle.
            std::thread::sleep(std::time::Duration::from_millis(60));
            for h in &handles {
                unsafe {
                    let _ = FindNextChangeNotification(*h);
                }
            }
        }
        for h in handles {
            unsafe {
                let _ = FindCloseChangeNotification(h);
            }
        }
    }
}

#[cfg(not(windows))]
fn watch_local(app: tauri::AppHandle) {
    loop {
        *LOCAL.lock() = sessions();
        publish(&app);
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
}

async fn poll_remote(app: tauri::AppHandle) {
    use tauri::Manager;
    let mut sig: Option<String> = None;
    loop {
        let url = app.state::<crate::AppState>().settings.read().providers.claude_sessions_url.clone();
        if url.trim().is_empty() {
            *REMOTE.lock() = None;
            *REMOTE_ERROR.lock() = None;
            publish(&app);
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            continue;
        }
        match super::stack::claude_sessions_since(&url, sig.as_deref()).await {
            Ok(v) => {
                let next = v.get("sig").and_then(Value::as_str).map(String::from);
                *REMOTE.lock() = Some(v);
                *REMOTE_ERROR.lock() = None;
                publish(&app);
                // An older claude-status has no long poll: it answers at once, so ask again in a while.
                if next.is_none() {
                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                }
                sig = next;
            }
            Err(e) => {
                *REMOTE_ERROR.lock() = Some(e);
                publish(&app);
                sig = None;
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }
    }
}
