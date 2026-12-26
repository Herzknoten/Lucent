//! Zoom's own Mute and Video buttons (Richard, 2026-12-13: « any chance u can mute the zoom mic instead and control it
//! there, along with video »). During a Zoom call Herzbar presses Zoom's buttons through UI Automation (what screen
//! readers use), without switching windows, and reads Zoom's state from their names: « Unmute … » means muted,
//! « Stop … video » means the camera is on.
//!
//! One thread owns the UIA objects ("lucent-zoom"); callers ask it with a short timeout. Found buttons are cached and
//! looked up again only when a cached one stops answering (the meeting window closed, the toolbar was rebuilt).

use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Serialize;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern, TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
    UIA_InvokePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, IsWindowVisible};

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoomState {
    /// Zoom's own mute (None: no meeting controls found).
    pub muted: Option<bool>,
    /// Zoom's camera is on.
    pub video: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Audio,
    Video,
}

/// Pure: what a Zoom button's accessible name says. `(Audio, true)` = this button unmutes, so Zoom is muted.
pub fn read_name(name: &str) -> Option<(Kind, bool)> {
    // Zoom appends state, hotkey and hints after commas (« Unmute, currently muted, Alt+A, … », seen 2026-12-13, long
    // enough to trip a length cap): only the text before the first comma names the action.
    let n = name.split(',').next().unwrap_or("").trim().to_ascii_lowercase();
    if n.is_empty() || n.len() > 60 {
        return None;
    }
    // « Unmute my audio », « Unmute, currently muted » / « Mute my audio », « Mute, currently unmuted ».
    if n.starts_with("unmute") {
        return Some((Kind::Audio, true));
    }
    if n.starts_with("mute") && !n.starts_with("mute all") && !n.contains("participant") {
        return Some((Kind::Audio, false));
    }
    // « Start my video » / « Start Video » (camera off) and « Stop my video » / « Stop Video » (camera on).
    let video = |verb: &str| n.starts_with(verb) && (n.contains(" video") && !n.contains("shar") && !n.contains("record"));
    if video("start") {
        return Some((Kind::Video, false));
    }
    if video("stop") {
        return Some((Kind::Video, true));
    }
    None
}

enum Op {
    Read,
    Toggle(Kind),
    Press(&'static [&'static str]),
}

/// Pure: a button whose name (before the first comma) is one of `names`, case-insensitive.
pub fn is_named(name: &str, names: &[&str]) -> bool {
    let n = name.split(',').next().unwrap_or("").trim().to_ascii_lowercase();
    names.iter().any(|w| n == *w)
}

/// Build 130: Zoom's Share button (opens its own picker) and Leave (Zoom asks to confirm, as when clicked there).
pub fn press(what: &str) -> Result<(), String> {
    let names: &'static [&'static str] = match what {
        "share" => &["share", "share screen", "new share", "stop share"],
        "leave" => &["leave", "end", "leave meeting"],
        _ => return Err(format!("unknown Zoom button: {what}")),
    };
    ask(Op::Press(names), Duration::from_secs(3)).map(|_| ())
}

struct Req {
    op: Op,
    reply: Sender<Result<ZoomState, String>>,
}

static TX: Lazy<Mutex<Option<Sender<Req>>>> = Lazy::new(|| Mutex::new(None));

fn sender() -> Option<Sender<Req>> {
    let mut g = TX.lock();
    if g.is_none() {
        let (tx, rx) = channel::<Req>();
        let spawned = std::thread::Builder::new().name("lucent-zoom".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let uia: Option<IUIAutomation> = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() };
            let mut cache = Cache::default();
            while let Ok(req) = rx.recv() {
                let result = match &uia {
                    None => Err("UI Automation is unavailable".to_string()),
                    Some(uia) => match req.op {
                        Op::Read => Ok(cache.read(uia)),
                        Op::Toggle(kind) => cache.toggle(uia, kind),
                        Op::Press(names) => press_named(uia, names).map(|_| ZoomState::default()),
                    },
                };
                let _ = req.reply.send(result);
            }
        });
        if spawned.is_err() {
            return None;
        }
        *g = Some(tx);
    }
    g.clone()
}

fn ask(op: Op, wait: Duration) -> Result<ZoomState, String> {
    let tx = sender().ok_or("no Zoom control thread")?;
    let (reply, rx) = channel();
    tx.send(Req { op, reply }).map_err(|_| "Zoom control thread stopped".to_string())?;
    rx.recv_timeout(wait).map_err(|_| "Zoom did not answer in time".to_string())?
}

/// Zoom's mute and camera, as its buttons say (both None outside a Zoom meeting).
pub fn state() -> ZoomState {
    ask(Op::Read, Duration::from_millis(1500)).unwrap_or_default()
}

/// Press Zoom's Mute/Unmute or Start/Stop Video. Returns the state after the press.
pub fn toggle(kind: Kind) -> Result<ZoomState, String> {
    ask(Op::Toggle(kind), Duration::from_secs(3))
}

#[derive(Default)]
struct Cache {
    audio: Option<IUIAutomationElement>,
    video: Option<IUIAutomationElement>,
    logged_miss: bool,
}

fn name_of(el: &IUIAutomationElement) -> Option<String> {
    unsafe { el.CurrentName() }.ok().map(|b| b.to_string())
}

impl Cache {
    fn from_cache(&self) -> Option<ZoomState> {
        let mut s = ZoomState::default();
        for el in [&self.audio, &self.video].into_iter().flatten() {
            match read_name(&name_of(el)?)? {
                (Kind::Audio, muted) => s.muted = Some(muted),
                (Kind::Video, on) => s.video = Some(on),
            }
        }
        (s.muted.is_some() || s.video.is_some()).then_some(s)
    }

    fn read(&mut self, uia: &IUIAutomation) -> ZoomState {
        if self.audio.is_some()
            && let Some(s) = self.from_cache()
        {
            return s;
        }
        self.find(uia)
    }

    /// Walk Zoom's visible top-level windows for the two buttons.
    fn find(&mut self, uia: &IUIAutomation) -> ZoomState {
        self.audio = None;
        self.video = None;
        let mut s = ZoomState::default();
        let mut seen = 0usize;
        for hwnd in zoom_windows() {
            let Ok(root) = (unsafe { uia.ElementFromHandle(hwnd) }) else { continue };
            let Ok(cond) = (unsafe { uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &windows::Win32::System::Variant::VARIANT::from(UIA_ButtonControlTypeId.0)) }) else {
                continue;
            };
            let Ok(all) = (unsafe { root.FindAll(TreeScope_Descendants, &cond) }) else { continue };
            let n = unsafe { all.Length() }.unwrap_or(0);
            seen += n as usize;
            for i in 0..n {
                let Ok(el) = (unsafe { all.GetElement(i) }) else { continue };
                let Some(name) = name_of(&el) else { continue };
                match read_name(&name) {
                    Some((Kind::Audio, muted)) if self.audio.is_none() => {
                        s.muted = Some(muted);
                        self.audio = Some(el);
                    }
                    Some((Kind::Video, on)) if self.video.is_none() => {
                        s.video = Some(on);
                        self.video = Some(el);
                    }
                    _ => {}
                }
            }
            if self.audio.is_some() && self.video.is_some() {
                break;
            }
        }
        if self.audio.is_none() && seen > 0 && !self.logged_miss {
            // The button names changed with a Zoom update: list them once so the matcher can follow.
            self.logged_miss = true;
            super::exit_log(&format!("zoom: no Mute button among {seen} buttons; names: {}", button_names(uia).join(" | ")));
        }
        s
    }

    fn toggle(&mut self, uia: &IUIAutomation, kind: Kind) -> Result<ZoomState, String> {
        let invoke = |el: &IUIAutomationElement| unsafe {
            el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke())
        };
        let pick = |c: &Cache| match kind {
            Kind::Audio => c.audio.clone(),
            Kind::Video => c.video.clone(),
        };
        let mut el = pick(self);
        let mut done = el.as_ref().is_some_and(|e| invoke(e).is_ok());
        if !done {
            self.find(uia);
            el = pick(self);
            done = el.as_ref().is_some_and(|e| invoke(e).is_ok());
        }
        if !done {
            return Err(match kind {
                Kind::Audio => "Zoom's Mute button was not found".into(),
                Kind::Video => "Zoom's Video button was not found".into(),
            });
        }
        // Zoom renames the button a moment after the press.
        let before = self.from_cache();
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(60));
            let now = self.from_cache();
            if now.is_some() && now != before {
                return Ok(now.unwrap_or_default());
            }
        }
        Ok(self.read(uia))
    }
}

fn press_named(uia: &IUIAutomation, names: &[&str]) -> Result<(), String> {
    for hwnd in zoom_windows() {
        let Ok(root) = (unsafe { uia.ElementFromHandle(hwnd) }) else { continue };
        let Ok(cond) = (unsafe { uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &windows::Win32::System::Variant::VARIANT::from(UIA_ButtonControlTypeId.0)) }) else {
            continue;
        };
        let Ok(all) = (unsafe { root.FindAll(TreeScope_Descendants, &cond) }) else { continue };
        for i in 0..unsafe { all.Length() }.unwrap_or(0) {
            let Ok(el) = (unsafe { all.GetElement(i) }) else { continue };
            if name_of(&el).is_some_and(|n| is_named(&n, names)) {
                return unsafe { el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()) }
                    .map_err(|e| format!("Zoom's button did not respond: {e}"));
            }
        }
    }
    Err(format!("Zoom has no « {} » button right now", names[0]))
}

/// Every button name in Zoom's windows (for the one-time miss log), at most 40.
fn button_names(uia: &IUIAutomation) -> Vec<String> {
    let mut out = Vec::new();
    for hwnd in zoom_windows() {
        let Ok(root) = (unsafe { uia.ElementFromHandle(hwnd) }) else { continue };
        let Ok(cond) = (unsafe { uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &windows::Win32::System::Variant::VARIANT::from(UIA_ButtonControlTypeId.0)) }) else {
            continue;
        };
        let Ok(all) = (unsafe { root.FindAll(TreeScope_Descendants, &cond) }) else { continue };
        for i in 0..unsafe { all.Length() }.unwrap_or(0) {
            if out.len() >= 40 {
                return out;
            }
            if let Ok(el) = unsafe { all.GetElement(i) }
                && let Some(n) = name_of(&el).filter(|n| !n.trim().is_empty())
            {
                out.push(n.chars().take(120).collect());
            }
        }
    }
    out
}

static MEETING_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn zoom_windows() -> Vec<HWND> {
    let all = zoom_windows_all();
    let meetings = MEETING_COUNT.load(std::sync::atomic::Ordering::Relaxed);
    all.into_iter().take(if meetings > 0 { meetings } else { 8 }).collect()
}

/// Zoom.exe's visible top-level windows, the meeting window first.
fn zoom_windows_all() -> Vec<HWND> {
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        let out = unsafe { &mut *(data.0 as *mut Vec<(bool, HWND)>) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return true.into();
        }
        let pid = super::apps_enum::window_pid(hwnd);
        // pid -> is Zoom, so the 4 s share check opens no process twice (pids are reused rarely; the map is small).
        static ZOOM_PIDS: Lazy<Mutex<std::collections::HashMap<u32, bool>>> = Lazy::new(|| Mutex::new(std::collections::HashMap::new()));
        let cached = ZOOM_PIDS.lock().get(&pid).copied();
        let is_zoom = cached.unwrap_or_else(|| {
            let z = super::apps_enum::process_image_path(pid)
                .map(|p| p.rsplit(['\\', '/']).next().unwrap_or("").eq_ignore_ascii_case("zoom.exe"))
                .unwrap_or(false);
            let mut m = ZOOM_PIDS.lock();
            if m.len() > 512 {
                m.clear();
            }
            m.insert(pid, z);
            z
        });
        if is_zoom {
            let class = super::window_manager::class_name(hwnd);
            out.push((class == "ConfMultiTabContentWndClass", hwnd));
        }
        true.into()
    }
    let mut found: Vec<(bool, HWND)> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize));
    }
    found.sort_by_key(|(meeting, _)| !*meeting);
    // The meeting window alone when it exists: Zoom's main window has dozens of unrelated buttons.
    MEETING_COUNT.store(found.iter().filter(|(m, _)| *m).count(), std::sync::atomic::Ordering::Relaxed);
    found.into_iter().map(|(_, h)| h).take(32).collect()
}

/// Build 119 (Richard: « only when sharing a screen that specific monitor's tiles should be hidden »): while Zoom shares,
/// it draws a click-through frame (layered, transparent, topmost) around what it shares. The monitor under that frame
/// is the shared one. No UI Automation: one EnumWindows over Zoom's windows.
pub fn shared_monitor() -> Option<RECT> {
    use windows::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect, WS_EX_LAYERED, WS_EX_TRANSPARENT};
    let mut classes: Vec<String> = Vec::new();
    let mut found = None;
    for hwnd in zoom_windows_all() {
        let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(hwnd, &mut r) };
        let class = super::window_manager::class_name(hwnd);
        classes.push(format!("{class} {}x{} ex {ex:#x}", r.right - r.left, r.bottom - r.top));
        let frame = ex & WS_EX_LAYERED.0 != 0 && ex & WS_EX_TRANSPARENT.0 != 0 && r.right - r.left >= 300 && r.bottom - r.top >= 200;
        if frame && found.is_none() {
            found = super::window_manager::monitor_rect_of(hwnd);
        }
    }
    log_classes(classes);
    found
}

/// Zoom's window list, logged when it changes (at most 30 times a run), so a share Herzbar misses can be traced.
fn log_classes(mut classes: Vec<String>) {
    static LAST: Mutex<(String, u32)> = Mutex::new((String::new(), 0));
    classes.sort();
    let line = classes.join(" | ");
    let mut g = LAST.lock();
    if g.0 != line && g.1 < 30 {
        g.1 += 1;
        g.0 = line.clone();
        super::exit_log(&format!("zoom windows: {line}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_names_say_the_state() {
        assert_eq!(read_name("Unmute my audio"), Some((Kind::Audio, true)));
        assert_eq!(read_name("Mute my audio"), Some((Kind::Audio, false)));
        assert_eq!(read_name("Unmute, currently muted, Alt+A"), Some((Kind::Audio, true)));
        assert_eq!(read_name("Mute"), Some((Kind::Audio, false)));
        assert_eq!(read_name("Start my video"), Some((Kind::Video, false)));
        assert_eq!(read_name("Stop Video"), Some((Kind::Video, true)));
        assert_eq!(read_name("Unmute my microphone, currently muted, Alt+A, press and hold the space bar to temporarily unmute yourself while muted"), Some((Kind::Audio, true)));
        assert_eq!(read_name("Stop my video, Alt+V"), Some((Kind::Video, true)));
        assert_eq!(read_name("Participants, open panel, 2 participants"), None);
        assert_eq!(read_name("Share, Alt+S"), None);
        assert_eq!(read_name("Mute All"), None);
        assert!(is_named("Share, Alt+S", &["share", "share screen"]));
        assert!(is_named("Leave, Alt+Q", &["leave", "end"]));
        assert!(!is_named("Share sound", &["share", "share screen"]));
        assert_eq!(read_name("Stop share"), None);
        assert_eq!(read_name("Stop recording video"), None);
        assert_eq!(read_name("Start Video Sharing"), None);
        assert_eq!(read_name("Participants"), None);
    }
}
