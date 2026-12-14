//! Quiet updates (Richard, 2026-12-12: « when i tell u i dont wanna be interrupted then u push via that »).
//!
//! Normally the helper session builds and installs each push itself. In quiet mode (`lucent://updates/mode?quiet=1`,
//! or the switch in Settings) Herzbar does it instead, without interrupting: every 10 minutes (or on
//! `lucent://updates/check`) it fetches the fork's branch; when there is something new it runs
//! `scripts\windows\herzbar-build.ps1` at below-normal priority with no window, and when that passes (tests included,
//! fail closed) the bar shows a small « Update ready » chip. Nothing installs until he clicks it; then
//! `herzbar-install.ps1` runs detached, quits Herzbar gracefully, installs and starts it again.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

pub const EVENT: &str = "updates:state";
const BRANCH: &str = "stack-widgets";
const BUILD_CACHE: &str = r"C:\BuildCache\lucent";
const EVERY: Duration = Duration::from_secs(10 * 60);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

#[derive(Debug, Clone, Serialize, PartialEq)]
// Fields too (`checkedAt`): `rename_all` alone renames only the variants (2026-12-13: the page got `checked_at`).
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum UpdateState {
    /// Quiet mode is off: the helper session installs updates itself.
    Off,
    /// Up to date as of the last check.
    Idle { checked_at: String },
    Building { version: String, notes: Vec<String> },
    Ready { version: String, setup: String, notes: Vec<String> },
    Installing { version: String },
    Failed { reason: String },
    /// The fork checkout or its scripts are not on this PC.
    Unavailable { reason: String },
}

static STATE: Mutex<UpdateState> = Mutex::new(UpdateState::Off);
static WANTED: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn state() -> UpdateState {
    STATE.lock().clone()
}

/// Every change is also written where the helper session can read it (2026-12-12: quiet mode failed with no trace):
/// `%APPDATA%\lucent\quiet-update.json` (the state now) and a line in exit.log when the kind of state changes.
fn set(app: &AppHandle, next: UpdateState) {
    let changed = std::mem::discriminant(&*STATE.lock()) != std::mem::discriminant(&next) || matches!(next, UpdateState::Failed { .. });
    *STATE.lock() = next.clone();
    if let Some(dir) = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(crate::storage::db::APP_DIR)) {
        let doc = serde_json::json!({ "at": chrono::Local::now().to_rfc3339(), "quiet": quiet(app), "status": &next });
        let _ = std::fs::write(dir.join("quiet-update.json"), doc.to_string());
    }
    if changed {
        crate::win32::exit_log(&format!("quiet update: {}", serde_json::to_string(&next).unwrap_or_default()));
    }
    let _ = app.emit(EVENT, next);
}

pub fn quiet(app: &AppHandle) -> bool {
    app.state::<crate::AppState>().db.kv_get(crate::url_actions::QUIET_UPDATES_KEY).is_some_and(|v| v == "1")
}

pub fn set_quiet(app: &AppHandle, on: bool) -> Result<(), String> {
    app.state::<crate::AppState>()
        .db
        .kv_set(crate::url_actions::QUIET_UPDATES_KEY, if on { "1" } else { "0" })
        .map_err(|e| e.to_string())?;
    crate::win32::exit_log(&format!("quiet update: mode {}", if on { "on" } else { "off" }));
    if on {
        request();
    } else if !matches!(state(), UpdateState::Ready { .. } | UpdateState::Building { .. } | UpdateState::Installing { .. }) {
        set(app, UpdateState::Off);
    }
    Ok(())
}

/// Check at the next tick (within a few seconds).
pub fn request() {
    WANTED.store(true, Ordering::SeqCst);
}

fn repo() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join(r"src\lucent-fork")
}

const GIT_TIMEOUT: Duration = Duration::from_secs(90);

/// git without a window, never waiting on a credential prompt (none can show: it would hang the check), killed after
/// 90 s. Found on PATH, else in Git for Windows' usual folders.
fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let spawn = |exe: &str| {
        Command::new(exe)
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    };
    let mut child = spawn("git")
        .or_else(|_| spawn(r"C:\Program Files\Git\cmd\git.exe"))
        .or_else(|_| {
            let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
            spawn(&format!(r"{local}\Programs\Git\cmd\git.exe"))
        })
        .map_err(|e| format!("git could not run: {e}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > GIT_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("git {} took over {} s (a credential prompt?)", args.first().unwrap_or(&""), GIT_TIMEOUT.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(format!("git: {e}")),
        }
    }
    let out = child.wait_with_output().map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git {} failed: {}", args.first().unwrap_or(&""), String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `"version": "2.1.5-98"` from a tauri.conf.json text.
pub fn conf_version(text: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(text).ok()?.get("version")?.as_str().map(str::to_string)
}

/// The commit subjects worth showing as « what's new »: newest first, at most 6, without merge noise.
pub fn notes_from_log(log: &str) -> Vec<String> {
    log.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("Merge ")).take(6).map(str::to_string).collect()
}

/// The setup the build script printed (`SETUP=<path>`).
pub fn setup_from_output(out: &str) -> Option<String> {
    out.lines().rev().find_map(|l| l.trim().strip_prefix("SETUP=")).map(|p| p.trim().to_string()).filter(|p| p.to_ascii_lowercase().ends_with("-setup.exe"))
}

fn setup_path(version: &str) -> PathBuf {
    Path::new(BUILD_CACHE).join(format!(r"local\bundle\nsis\Herzbar_{version}_x64-setup.exe"))
}

fn check(app: &AppHandle) {
    let repo = repo();
    if !repo.join(r"scripts\windows\herzbar-build.ps1").is_file() {
        set(app, UpdateState::Unavailable { reason: format!("no fork checkout with its build script at {}", repo.display()) });
        return;
    }
    let running = app.package_info().version.to_string();
    if let Err(e) = git(&repo, &["fetch", "-q", "origin", BRANCH]) {
        set(app, UpdateState::Failed { reason: e });
        return;
    }
    let head = git(&repo, &["rev-parse", "HEAD"]).unwrap_or_default();
    let fetched = git(&repo, &["rev-parse", "FETCH_HEAD"]).unwrap_or_default();
    let version = git(&repo, &["show", "FETCH_HEAD:src-tauri/tauri.conf.json"]).ok().and_then(|t| conf_version(&t)).unwrap_or_default();
    if version.is_empty() || version == running {
        set(app, UpdateState::Idle { checked_at: chrono::Local::now().format("%H:%M").to_string() });
        return;
    }
    // What's new since the version running now: from the commit that set tauri.conf.json to that version (the oldest
    // commit whose diff adds or drops that exact line is the one that added it). Unknown: the last 6 subjects.
    let since = git(&repo, &["log", "--format=%H", &format!("-S\"version\": \"{running}\""), "FETCH_HEAD", "--", "src-tauri/tauri.conf.json"])
        .ok()
        .and_then(|out| out.lines().last().map(str::to_string))
        .filter(|c| c.len() >= 7);
    let range = since.map(|c| format!("{c}..FETCH_HEAD")).unwrap_or_else(|| "-6".to_string());
    let notes = notes_from_log(&git(&repo, &["log", "--format=%s", &range]).unwrap_or_default());
    // Built earlier (Herzbar restarted before he clicked): ready again without rebuilding.
    let prebuilt = setup_path(&version);
    if head == fetched && prebuilt.is_file() {
        set(app, UpdateState::Ready { version, setup: prebuilt.to_string_lossy().into_owned(), notes });
        return;
    }
    set(app, UpdateState::Building { version: version.clone(), notes: notes.clone() });
    let script = repo.join(r"scripts\windows\herzbar-build.ps1");
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .stdin(Stdio::null())
        .output();
    let out = match out {
        Ok(o) => o,
        Err(e) => {
            set(app, UpdateState::Failed { reason: format!("the build script could not start: {e}") });
            return;
        }
    };
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let log = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"lucent\quiet-update.log"));
    if let Some(log) = &log {
        let _ = std::fs::write(log, format!("{text}\n--- stderr ---\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    match (out.status.success(), setup_from_output(&text)) {
        (true, Some(setup)) => {
            crate::win32::exit_log(&format!("quiet update ready: {version}"));
            set(app, UpdateState::Ready { version, setup, notes });
        }
        _ => {
            let why = if text.contains("TESTS_FAILED") {
                "the tests failed".to_string()
            } else {
                text.lines().rev().find(|l| l.contains("FAILED") || l.starts_with("TAURI_EXIT") || l.starts_with("NO_FRESH")).unwrap_or("the build failed").to_string()
            };
            crate::win32::exit_log(&format!("quiet update failed: {why}"));
            set(app, UpdateState::Failed { reason: format!("{why} (log: %APPDATA%\\lucent\\quiet-update.log)") });
        }
    }
}

/// He clicked the chip: the installer runs on its own (it quits this Herzbar, installs, starts the new one).
pub fn install(app: &AppHandle) -> Result<(), String> {
    let UpdateState::Ready { version, setup, .. } = state() else {
        return Err("no update is ready".into());
    };
    if !Path::new(&setup).is_file() {
        set(app, UpdateState::Failed { reason: "the built setup is gone: checking again".into() });
        request();
        return Err("the built setup is gone".into());
    }
    let script = repo().join(r"scripts\windows\herzbar-install.ps1");
    let spawn = |flags: u32| {
        Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .arg("-Setup")
            .arg(&setup)
            .creation_flags(flags)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    let base = CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    spawn(base | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| spawn(base)).map_err(|e| format!("the installer could not start: {e}"))?;
    crate::win32::exit_log(&format!("quiet update: installing {version}"));
    set(app, UpdateState::Installing { version });
    Ok(())
}

/// The background loop: checks every 10 minutes in quiet mode, or when asked.
pub fn start(app: AppHandle) {
    std::thread::Builder::new()
        .name("lucent-quiet-update".into())
        .spawn(move || {
            let mut last: Option<Instant> = None;
            crate::win32::exit_log(&format!("quiet update: watcher started (quiet {})", quiet(&app)));
            if quiet(&app) {
                set(&app, UpdateState::Idle { checked_at: "–".into() });
            }
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let asked = WANTED.swap(false, Ordering::SeqCst);
                if !quiet(&app) {
                    continue;
                }
                let due = asked || last.is_none_or(|t| t.elapsed() >= EVERY);
                let busy = matches!(state(), UpdateState::Building { .. } | UpdateState::Installing { .. });
                if !due || busy || BUSY.swap(true, Ordering::SeqCst) {
                    continue;
                }
                // A ready update stays ready until a newer push arrives (the check finds a newer version) or he clicks.
                let before = state();
                check(&app);
                if let (UpdateState::Ready { .. }, UpdateState::Idle { .. }) = (&before, state()) {
                    set(&app, before);
                }
                last = Some(Instant::now());
                BUSY.store(false, Ordering::SeqCst);
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::{UpdateState, conf_version, notes_from_log, setup_from_output};

    #[test]
    fn state_serializes_as_the_page_reads_it() {
        let v = serde_json::to_value(UpdateState::Idle { checked_at: "01:48".into() }).unwrap();
        assert_eq!(v, serde_json::json!({"state": "idle", "checkedAt": "01:48"}));
    }

    #[test]
    fn parses_script_output_versions_and_notes() {
        assert_eq!(conf_version(r#"{"productName":"Herzbar","version":"2.1.5-98"}"#).as_deref(), Some("2.1.5-98"));
        assert_eq!(conf_version("nope"), None);
        let out = "abc123 Build 98\nTAURI_EXIT=0\nSETUP=C:\\BuildCache\\lucent\\local\\bundle\\nsis\\Herzbar_2.1.5-98_x64-setup.exe\n";
        assert_eq!(setup_from_output(out).as_deref(), Some(r"C:\BuildCache\lucent\local\bundle\nsis\Herzbar_2.1.5-98_x64-setup.exe"));
        assert_eq!(setup_from_output("SETUP=C:\\evil.bat"), None);
        assert_eq!(setup_from_output("TAURI_EXIT=1"), None);
        let notes = notes_from_log("Build 98: quiet updates\nMerge branch x\n\nBuild 97: inbox\n");
        assert_eq!(notes, vec!["Build 98: quiet updates", "Build 97: inbox"]);
    }
}
