//! `lucent://` action links (Richard, 2026-12-12: his Logi buttons and Raycast quicklinks drive Herzbar).
//!
//! - Windows opens `lucent://…` with the exe (`HKCU\Software\Classes\lucent`, written at every start so it follows
//!   the install path). A second Herzbar cannot start (single-instance mutex): it hands the link to the running one
//!   over a local named pipe and exits.
//! - Every action is harmless to repeat and touches only what Herzbar's own buttons touch (syncfit's folders stay
//!   refused by `syncthing::editable`). Each shows a short toast so a link that did something is visible.
//!
//! Launching one from a script: `Start-Process 'lucent://…'` (ShellExecute). `explorer.exe "lucent://…?a=b"` silently drops
//! links that carry a query (2026-12-13), so it never reaches Herzbar.
//!
//! Links:
//! - `lucent://mic/toggle`, `mic/mute`, `mic/unmute` (also Win+Alt+M)
//! - `lucent://audio/output/next`, `audio/output?name=headphones`, `audio/input/next`, `audio/input?name=…`
//! - `lucent://awake?minutes=30` (no minutes: until turned off), `lucent://awake/off`
//! - `lucent://sync/pause?folder=ID`, `sync/resume?folder=ID`, `sync/rescan?folder=ID`
//! - `lucent://settings?tab=advanced`, `lucent://sessions/next`
//! - `lucent://diag/threads`: which of Herzbar's threads use the CPU (`%APPDATA%\herzbar\threads.txt`)
//! - `lucent://updates/mode?quiet=1|0`, `lucent://updates/check` (quiet updates, `self_update`)

use tauri::{AppHandle, Emitter, Manager};

pub const SCHEME: &str = "herzbar";
/// The former name's scheme keeps working (build 143): links written before the rename, and the helper session's.
pub const OLD_SCHEME: &str = "lucent";

/// Pure: what follows `herzbar://` or `lucent://` in `url`, None for any other link.
pub fn after_scheme(url: &str) -> Option<&str> {
    [SCHEME, OLD_SCHEME].into_iter().find_map(|s| {
        let n = s.len() + 3;
        url.get(..n).filter(|p| p.get(..s.len()).is_some_and(|h| h.eq_ignore_ascii_case(s)) && p.get(s.len()..) == Some("://")).map(|_| &url[n..])
    })
}
const MAX_URL: usize = 2048;
pub const QUIET_UPDATES_KEY: &str = "updates_quiet";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mic {
    Toggle,
    Mute,
    Unmute,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Next,
    Named(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Mic(Mic),
    Output(Pick),
    Input(Pick),
    /// `None`: until turned off; `Some(0)`: off.
    Awake(Option<u32>),
    SyncPause { folder: String, paused: bool },
    SyncRescan(String),
    Settings(Option<String>),
    SessionsNext,
    /// The « Arrange windows » popup.
    Arrange,
    /// Bring the arranged group of windows to the front.
    ArrangeGroup,
    /// `herzbar://windows/tidy`: every screen's windows into a neat grid.
    Tidy,
    UpdatesQuiet(bool),
    UpdatesCheck,
    /// Per-thread CPU report (build 99).
    DiagThreads,
    /// Restore the taskbar and quit (build 160): the installer's way to close the bar, which does not depend on a
    /// window message reaching it.
    Quit,
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses `lucent://host/path?query` (case-insensitive route, decoded query).
pub fn parse(url: &str) -> Result<Action, String> {
    // The shell or a launcher may add a trailing slash (`lucent://updates/mode?quiet=1/`) or quotes.
    let url = url.trim().trim_matches('"').trim_end_matches('/');
    if url.len() > MAX_URL {
        return Err("link too long".into());
    }
    let rest = after_scheme(url).ok_or("not a herzbar:// link")?;
    let (route, query) = rest.split_once('?').unwrap_or((rest, ""));
    let route = route.trim_matches('/').to_ascii_lowercase();
    let q = |key: &str| {
        query
            .split('&')
            .filter_map(|kv| kv.split_once('=').or(Some((kv, ""))))
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| decode(v))
    };
    let folder = || q("folder").filter(|f| !f.is_empty()).ok_or_else(|| "which folder? add ?folder=ID".to_string());
    let pick = || match q("name").filter(|n| !n.trim().is_empty()) {
        Some(n) => Ok(Pick::Named(n.trim().to_string())),
        None => Err("add ?name=… or use /next".to_string()),
    };
    Ok(match route.as_str() {
        "mic" | "mic/toggle" => Action::Mic(Mic::Toggle),
        "mic/mute" => Action::Mic(Mic::Mute),
        "mic/unmute" => Action::Mic(Mic::Unmute),
        "audio/output/next" => Action::Output(Pick::Next),
        "audio/output" => Action::Output(pick()?),
        "audio/input/next" => Action::Input(Pick::Next),
        "audio/input" => Action::Input(pick()?),
        "awake" | "awake/on" => match q("minutes") {
            None => Action::Awake(None),
            Some(m) => Action::Awake(Some(m.trim().parse::<u32>().map_err(|_| "minutes must be a number")?.min(24 * 60))),
        },
        "awake/off" => Action::Awake(Some(0)),
        "sync/pause" => Action::SyncPause { folder: folder()?, paused: true },
        "sync/resume" => Action::SyncPause { folder: folder()?, paused: false },
        "sync/rescan" => Action::SyncRescan(folder()?),
        "settings" => Action::Settings(q("tab").filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))),
        "sessions/next" | "agent/next" => Action::SessionsNext,
        "updates/mode" => Action::UpdatesQuiet(matches!(q("quiet").as_deref(), Some("1" | "true" | "on"))),
        "updates/check" => Action::UpdatesCheck,
        "diag/threads" => Action::DiagThreads,
        "app/quit" => Action::Quit,
        "windows/arrange" => Action::Arrange,
        "windows/group" => Action::ArrangeGroup,
        "windows/tidy" => Action::Tidy,
        other => return Err(format!("unknown link « {other} »")),
    })
}

/// The next endpoint after the default (wraps), or the first whose name contains `name` (case-insensitive).
pub fn choose<'a>(list: &'a [(String, String, bool)], pick: &Pick) -> Option<&'a (String, String, bool)> {
    match pick {
        Pick::Next => {
            let at = list.iter().position(|e| e.2)?;
            list.get((at + 1) % list.len()).filter(|e| !e.2)
        }
        Pick::Named(n) => {
            let n = n.to_lowercase();
            list.iter().find(|e| e.1.to_lowercase() == n).or_else(|| list.iter().find(|e| e.1.to_lowercase().contains(&n)))
        }
    }
}

/// The link among the process arguments, if Herzbar was opened by one.
pub fn url_arg() -> Option<String> {
    std::env::args().skip(1).find(|a| after_scheme(a).is_some_and(|rest| !rest.is_empty()))
}

fn toast(app: &AppHandle, id: &str, title: &str, subtitle: Option<&str>) {
    let mut spec = serde_json::json!({ "id": id, "kind": "system", "title": title, "durationMs": 1800 });
    if let Some(s) = subtitle {
        spec["subtitle"] = s.into();
    }
    crate::win32::window_manager::push_toast(app, spec);
}

/// Runs a link (from the pipe, the first start's arguments or a hotkey) on its own thread.
pub fn open(app: &AppHandle, url: &str) {
    crate::diagnostics::action("link", url.split('?').next().unwrap_or(url));
    let shown: String = url.chars().filter(|c| !c.is_control()).take(200).collect();
    crate::win32::exit_log(&format!("link received: {shown}"));
    match parse(url) {
        Ok(action) => run_logged(app, action, Some(shown)),
        Err(e) => {
            crate::win32::exit_log(&format!("link: {shown} -> not understood: {e}"));
            toast(app, "lucent-link", "Herzbar link not understood", Some(&e));
        }
    }
}

pub fn run(app: &AppHandle, action: Action) {
    run_logged(app, action, None);
}

/// Links (not hotkeys) leave a line in exit.log with what they did, so a link can be checked without seeing the screen.
fn run_logged(app: &AppHandle, action: Action, link: Option<String>) {
    let app = app.clone();
    std::thread::spawn(move || {
        let what = format!("{action:?}");
        let result = perform(&app, action);
        if let Some(link) = link {
            crate::win32::exit_log(&format!("link: {link} -> {what} -> {}", result.as_ref().map(|_| "ok".to_string()).unwrap_or_else(|e| format!("error: {e}"))));
        }
        if let Err(e) = result {
            toast(&app, "lucent-link", "Herzbar link failed", Some(&e));
        }
    });
}

fn perform(app: &AppHandle, action: Action) -> Result<(), String> {
    use crate::win32::{av_mixer, microphone};
    match action {
        Action::Mic(op) => {
            // Build 118: in a Zoom call the hotkey presses Zoom's own Mute (Richard: « mute the zoom mic instead »).
            let call = crate::win32::calls::current();
            let in_zoom = call.app.as_deref() == Some("Zoom") || crate::meeting::state().app.as_deref() == Some("Zoom");
            if in_zoom {
                use crate::win32::zoom_ctl;
                // Zoom's state fresh from its button (the watcher's copy can be 4 s old or missing).
                let zoom_muted = zoom_ctl::state().muted;
                let want = match (op.clone(), zoom_muted) {
                    (Mic::Toggle, Some(m)) => Some(!m),
                    (Mic::Mute, _) => Some(true),
                    (Mic::Unmute, _) => Some(false),
                    (Mic::Toggle, None) => None,
                };
                if let (Some(want), Some(now_muted)) = (want, zoom_muted) {
                    if want != now_muted {
                        match zoom_ctl::toggle(zoom_ctl::Kind::Audio) {
                            Ok(z) => {
                                if z.muted == Some(false) && microphone::state().muted {
                                    let _ = microphone::set_mute(false);
                                    let _ = av_mixer::set_input_mute(false);
                                    let _ = app.emit("mic:muted", false);
                                }
                                crate::win32::calls::publish_zoom(app, z);
                                return Ok(());
                            }
                            Err(e) => crate::win32::exit_log(&format!("zoom: hotkey mute failed, using Windows mute: {e}")),
                        }
                    } else {
                        return Ok(());
                    }
                }
                // Zoom's button was not found: Windows' mute below, as before.
            }
            let now = microphone::state();
            if !now.available {
                return Err("no microphone".into());
            }
            let muted = match op {
                Mic::Toggle => !now.muted,
                Mic::Mute => true,
                Mic::Unmute => false,
            };
            microphone::set_mute(muted)?;
            // The default recording device too, when it differs from the communications one.
            let _ = av_mixer::set_input_mute(muted);
            let _ = app.emit("mic:muted", muted);
            let sub = match crate::win32::sentinel::mic_hotkey() {
                Some(k) => format!("{} · {k}", now.name),
                None => now.name.clone(),
            };
            toast(app, "mic-mute", if muted { "Microphone muted" } else { "Microphone on" }, Some(&sub));
        }
        Action::Output(pick) => {
            let st = av_mixer::state()?;
            let list: Vec<_> = st.outputs.iter().map(|e| (e.id.clone(), e.name.clone(), e.is_default)).collect();
            let (id, name, _) = choose(&list, &pick).ok_or("no such output")?.clone();
            crate::win32::audio::set_default_device(id)?;
            toast(app, "audio-output", "Sound output", Some(&name));
        }
        Action::Input(pick) => {
            let st = av_mixer::state()?;
            let list: Vec<_> = st.inputs.iter().map(|e| (e.id.clone(), e.name.clone(), e.is_default)).collect();
            let (id, name, _) = choose(&list, &pick).ok_or("no such microphone")?.clone();
            av_mixer::set_input_device(&id)?;
            toast(app, "audio-input", "Microphone", Some(&name));
        }
        Action::Awake(minutes) => {
            let display = crate::win32::keep_awake::current().display;
            let st = crate::win32::keep_awake::set(app, minutes, display)?;
            let sub = match minutes {
                Some(0) => None,
                Some(m) => Some(format!("for {m} min")),
                None => Some("until turned off".to_string()),
            };
            toast(app, "keep-awake", if st.active { "Keeping awake" } else { "Keep awake off" }, sub.as_deref());
        }
        Action::SyncPause { folder, paused } => {
            tauri::async_runtime::block_on(crate::win32::syncthing::set_paused(app, &folder, paused))?;
            toast(app, "sync-link", if paused { "Sync paused" } else { "Sync resumed" }, Some(&folder));
        }
        Action::SyncRescan(folder) => {
            tauri::async_runtime::block_on(crate::win32::syncthing::rescan(&folder))?;
            toast(app, "sync-link", "Rescanning", Some(&folder));
        }
        Action::Settings(tab) => {
            let h = app.clone();
            app.run_on_main_thread(move || {
                let _ = crate::win32::window_manager::open_modal(&h, "settings", tab.as_deref());
            })
            .map_err(|e| e.to_string())?;
        }
        Action::ArrangeGroup => {
            crate::win32::tile::summon()?;
        }
        Action::Tidy => {
            let h = app.clone();
            std::thread::spawn(move || {
                crate::win32::setup_layouts::tidy_all(&h.state::<crate::AppState>().db, true);
            });
        }
        Action::Arrange => {
            let h = app.clone();
            app.run_on_main_thread(move || {
                let _ = crate::win32::window_manager::open_modal(&h, "arrange", None);
            })
            .map_err(|e| e.to_string())?;
        }
        Action::SessionsNext => {
            let _ = app.emit_to("dock", "sessions:jump", ());
        }
        Action::UpdatesQuiet(quiet) => {
            crate::self_update::set_quiet(app, quiet)?;
            toast(app, "updates-mode", if quiet { "Quiet updates on" } else { "Quiet updates off" }, None);
        }
        Action::Quit => crate::restore_and_quit(app, "herzbar://app/quit (installer)"),
        Action::DiagThreads => {
            toast(app, "diag-threads", "Measuring Herzbar's threads for 10 s", None);
            let path = crate::win32::thread_cpu::report()?;
            toast(app, "diag-threads", "Thread report saved", Some(&path));
        }
        Action::UpdatesCheck => {
            if crate::self_update::quiet(app) {
                crate::self_update::request();
                toast(app, "updates-mode", "Checking for an update", None);
            } else {
                toast(app, "updates-mode", "Quiet updates are off", Some("lucent://updates/mode?quiet=1 turns them on"));
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ Windows: scheme registration and the pipe

#[cfg(windows)]
fn pipe_name() -> String {
    let user: String = std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!(r"\\.\pipe\lucent-links-{user}")
}

/// `HKCU\Software\Classes\lucent` → this exe. Per user: no admin, and it follows a reinstall to another folder.
#[cfg(windows)]
pub fn register_scheme() {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    use windows::core::HSTRING;
    let Ok(exe) = std::env::current_exe() else { return };
    let command = format!("\"{}\" \"%1\"", exe.display());
    let set = |key: &str, name: Option<&str>, value: &str| unsafe {
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let name_h = name.map(HSTRING::from);
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            name_h.as_ref().map(|h| windows::core::PCWSTR(h.as_ptr())).unwrap_or(windows::core::PCWSTR::null()),
            REG_SZ.0,
            Some(wide.as_ptr() as *const _),
            (wide.len() * 2) as u32,
        );
    };
    // Both names point at this exe: the old install's uninstall removed the exe `lucent://` pointed at.
    for scheme in [SCHEME, OLD_SCHEME] {
        set(&format!(r"Software\Classes\{scheme}"), None, "URL:Herzbar");
        set(&format!(r"Software\Classes\{scheme}"), Some("URL Protocol"), "");
        set(&format!(r"Software\Classes\{scheme}\shell\open\command"), None, &command);
    }
}

/// A second Herzbar hands its link to the running one (true when delivered).
#[cfg(windows)]
pub fn forward(url: &str) -> bool {
    use std::io::Write;
    for _ in 0..20 {
        match std::fs::OpenOptions::new().write(true).open(pipe_name()) {
            Ok(mut f) => return f.write_all(url.as_bytes()).is_ok(),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
    false
}

/// Listens for links from later launches; one at a time, local clients only.
#[cfg(windows)]
pub fn serve(app: AppHandle) {
    use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, PIPE_ACCESS_INBOUND, ReadFile};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows::core::HSTRING;
    std::thread::Builder::new()
        .name("lucent-links".into())
        .spawn(move || {
            let name = HSTRING::from(pipe_name());
            loop {
                let pipe = unsafe {
                    CreateNamedPipeW(
                        &name,
                        FILE_FLAGS_AND_ATTRIBUTES(PIPE_ACCESS_INBOUND.0),
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                        1,
                        0,
                        MAX_URL as u32,
                        0,
                        None,
                    )
                };
                if pipe == INVALID_HANDLE_VALUE {
                    crate::win32::exit_log("lucent:// links: the pipe could not be created");
                    return;
                }
                let connected = unsafe { ConnectNamedPipe(pipe, None) }.is_ok() || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
                if connected {
                    let mut buf = vec![0u8; MAX_URL];
                    let mut read = 0u32;
                    let ok = unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut read), None) }.is_ok();
                    if !ok || read == 0 {
                        crate::win32::exit_log(&format!("link pipe: a client connected but nothing was read (ok {ok}, {read} bytes)"));
                    }
                    if read > 0 {
                        let url = String::from_utf8_lossy(&buf[..read as usize]).into_owned();
                        open(&app, &url);
                    }
                    let _ = unsafe { DisconnectNamedPipe(pipe) };
                }
                let _ = unsafe { CloseHandle(pipe) };
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::{Action, Mic, Pick, choose, decode, parse};

    #[test]
    fn routes_parse() {
        assert_eq!(parse("lucent://mic/toggle"), Ok(Action::Mic(Mic::Toggle)));
        assert_eq!(parse("LUCENT://Mic/Mute/"), Ok(Action::Mic(Mic::Mute)));
        assert_eq!(parse("lucent://audio/output?name=Head%20phones"), Ok(Action::Output(Pick::Named("Head phones".into()))));
        assert_eq!(parse("lucent://audio/input/next"), Ok(Action::Input(Pick::Next)));
        assert!(parse("lucent://audio/output").is_err());
        assert_eq!(parse("lucent://awake?minutes=30"), Ok(Action::Awake(Some(30))));
        assert_eq!(parse("lucent://awake"), Ok(Action::Awake(None)));
        assert_eq!(parse("lucent://awake/off"), Ok(Action::Awake(Some(0))));
        assert!(parse("lucent://awake?minutes=x").is_err());
        assert_eq!(parse("lucent://sync/pause?folder=abc-12"), Ok(Action::SyncPause { folder: "abc-12".into(), paused: true }));
        assert!(parse("lucent://sync/rescan").is_err());
        assert_eq!(parse("lucent://settings?tab=advanced"), Ok(Action::Settings(Some("advanced".into()))));
        assert_eq!(parse("lucent://settings?tab=<script>"), Ok(Action::Settings(None)));
        assert_eq!(parse("lucent://updates/mode?quiet=1"), Ok(Action::UpdatesQuiet(true)));
        assert_eq!(parse("lucent://updates/mode?quiet=0"), Ok(Action::UpdatesQuiet(false)));
        assert_eq!(parse("lucent://diag/threads"), Ok(Action::DiagThreads));
        assert_eq!(parse("herzbar://app/quit"), Ok(Action::Quit));
        assert_eq!(parse("herzbar://windows/arrange"), Ok(Action::Arrange));
        assert_eq!(parse("herzbar://windows/tidy"), Ok(Action::Tidy));
        assert!(parse("lucent://nope").is_err());
        // Build 143: the new name's scheme, and the old one still.
        assert_eq!(parse("herzbar://mic/toggle"), Ok(Action::Mic(Mic::Toggle)));
        assert_eq!(parse("HERZBAR://awake/off"), Ok(Action::Awake(Some(0))));
        assert!(parse("https://mic/toggle").is_err());
        assert!(parse("lucentx://mic/toggle").is_err());
        assert!(parse("http://mic/toggle").is_err());
        assert!(parse("lucent:/").is_err());
        assert_eq!(parse("lucent://updates/mode?quiet=1/"), Ok(Action::UpdatesQuiet(true)), "trailing slash from the shell");
        assert_eq!(parse("\"lucent://mic/mute/\""), Ok(Action::Mic(Mic::Mute)));
    }

    #[test]
    fn decoding_is_safe_on_broken_escapes() {
        assert_eq!(decode("a%2Fb+c"), "a/b c");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("%zz"), "%zz");
        assert_eq!(decode("%e2%9c%93"), "✓");
    }

    #[test]
    fn choose_next_and_by_name() {
        let l = vec![("1".into(), "Speakers".into(), false), ("2".into(), "Headphones (WH-1000)".into(), true), ("3".into(), "Dell U2723".into(), false)];
        assert_eq!(choose(&l, &Pick::Next).unwrap().0, "3");
        let l2 = vec![l[0].clone(), l[2].clone(), l[1].clone()];
        assert_eq!(choose(&l2, &Pick::Next).unwrap().0, "1", "wraps to the first");
        assert_eq!(choose(&l, &Pick::Named("headphones".into())).unwrap().0, "2");
        assert_eq!(choose(&l, &Pick::Named("dell u2723".into())).unwrap().0, "3", "exact name first");
        assert!(choose(&l, &Pick::Named("tv".into())).is_none());
        assert!(choose(&[], &Pick::Next).is_none());
    }
}
