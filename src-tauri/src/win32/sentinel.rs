//! Hidden top-level "sentinel" window running its own message loop.
//!
//! It owns everything that must react even when the webviews are wedged:
//! * global emergency hotkey Ctrl+Alt+Shift+R (RegisterHotKey)
//! * WM_QUERYENDSESSION / WM_ENDSESSION (logoff / shutdown) -> restore taskbar
//! * "TaskbarCreated" broadcast (Explorer restart) -> re-apply taskbar mode
//! * EVENT_SYSTEM_FOREGROUND WinEvent hook -> last external foreground window
//! * opt-in Alt+Space search hotkey (`searchHotkey`), registered and released on this thread
//! * shell hook (RegisterShellHookWindow): HSHELL_FLASH, an app asking for attention (FlashWindowEx)
//! * the work-area appbars of « Réserver l'espace » (appbar.rs), which need a thread that pumps messages

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, Ordering};

use once_cell::sync::OnceCell;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, EVENT_SYSTEM_FOREGROUND, GetMessageW,
    MSG, RegisterClassW, RegisterShellHookWindow, RegisterWindowMessageW, TranslateMessage, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_ENDSESSION, WM_HOTKEY, WM_QUERYENDSESSION, WNDCLASSW,
    WM_CLOSE, WM_INPUT, WM_TIMER, SetTimer, KillTimer, WS_EX_TOOLWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT, WS_POPUP, LWA_ALPHA,
    SetLayeredWindowAttributes, ShowWindow, SW_SHOWNOACTIVATE, DestroyWindow, PostThreadMessageW, WM_QUIT, WM_DEVICECHANGE,
    DEVICE_NOTIFY_WINDOW_HANDLE, PBT_POWERSETTINGCHANGE, WM_POWERBROADCAST, PostMessageW, SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_APP,
};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification};
use windows::Win32::System::SystemServices::GUID_SESSION_DISPLAY_STATUS;
use windows::Win32::UI::WindowsAndMessaging::{WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, WTS_SESSION_LOGON, WTS_SESSION_UNLOCK};
use windows::Win32::System::Power::{POWERBROADCAST_SETTING, RegisterPowerSettingNotification, UnregisterPowerSettingNotification};

use super::brightness;

/// `dbt.h`: a device (here a volume, broadcast to every top-level window) arrived / was removed.
const DBT_DEVICEARRIVAL: u32 = 0x8000;
const DBT_DEVICEREMOVECOMPLETE: u32 = 0x8004;
use windows::core::w;

use super::taskbar;

pub const HOTKEY_RESTORE_ID: i32 = 0x4C42; // "LB"
pub const HOTKEY_SEARCH_ID: i32 = 0x4C53; // "LS"
pub const HOTKEY_REPORT_ID: i32 = 0x4C52; // "LR"
pub const HOTKEY_PRESENT_ID: i32 = 0x4C50; // "LP"
pub const HOTKEY_SESSION_ID: i32 = 0x4C4A; // "LJ"
pub const HOTKEY_MIC_ID: i32 = 0x4C4D; // "LM"
pub const HOTKEY_TASK_ID: i32 = 0x4C54; // "LT"
pub const HOTKEY_APPROVE_ID: i32 = 0x4C59; // "LY"
pub const HOTKEY_NOTE_ID: i32 = 0x4C4E; // "LN"
pub const HOTKEY_GROUP_ID: i32 = 0x4C47; // "LG"
static MIC_HOTKEY: parking_lot::Mutex<Option<String>> = parking_lot::Mutex::new(None);
/// The shortcut chosen in Settings (build 162); empty: Win+Alt+M, as before.
static MIC_WANTED: parking_lot::Mutex<String> = parking_lot::Mutex::new(String::new());
const WM_APP_MIC_HOTKEY: u32 = WM_APP + 0x36;
const MIC_DEFAULT: &str = "Win+Alt+M";

/// The microphone mute hotkey that is registered now (another app may own the wanted one).
pub fn mic_hotkey() -> Option<String> {
    MIC_HOTKEY.lock().clone()
}

/// Pure: « Ctrl+Alt+F9 » -> (modifier bits as RegisterHotKey takes them, virtual key, the tidy spelling). One key
/// (a letter, a digit, F1 to F24) and at least one of Ctrl / Alt / Win, so typing never triggers it; F13 to F24 may
/// stand alone.
pub fn parse_hotkey(spec: &str) -> Option<(u32, u32, String)> {
    let (mut mods, mut key): (u32, Option<(u32, String)>) = (0, None);
    for part in spec.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "alt" => mods |= 1,
            "ctrl" | "control" => mods |= 2,
            "shift" => mods |= 4,
            "win" | "meta" | "super" => mods |= 8,
            k => {
                if key.is_some() {
                    return None;
                }
                let b = k.as_bytes();
                key = Some(if b.len() == 1 && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) {
                    (u32::from(b[0].to_ascii_uppercase()), k.to_ascii_uppercase())
                } else if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)) {
                    (0x70 + n - 1, format!("F{n}"))
                } else {
                    return None;
                });
            }
        }
    }
    let (vk, name) = key?;
    if mods & (1 | 2 | 8) == 0 && !(0x7C..=0x87).contains(&vk) {
        return None;
    }
    let mut out: Vec<&str> = Vec::new();
    for (bit, label) in [(2, "Ctrl"), (8, "Win"), (1, "Alt"), (4, "Shift")] {
        if mods & bit != 0 {
            out.push(label);
        }
    }
    Some((mods, vk, format!("{}{}{name}", out.join("+"), if out.is_empty() { "" } else { "+" })))
}

/// Registers the wanted mute shortcut on the sentinel's thread, releasing the previous one.
fn apply_mic_hotkey(hwnd: HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS;
    let wanted = MIC_WANTED.lock().clone();
    let spec = if wanted.trim().is_empty() { MIC_DEFAULT.to_string() } else { wanted };
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_MIC_ID);
    }
    let registered = parse_hotkey(&spec).and_then(|(mods, vk, name)| unsafe { RegisterHotKey(Some(hwnd), HOTKEY_MIC_ID, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, vk).ok().map(|()| name) });
    match &registered {
        Some(name) => super::exit_log(&format!("microphone mute hotkey: {name}")),
        None => super::exit_log(&format!("microphone mute hotkey: none ({spec} is taken by another app or not a shortcut)")),
    }
    *MIC_HOTKEY.lock() = registered;
}

// Build 165: the approve shortcut can be chosen too (Win+Alt+Y is taken on Richard's laptop, like Win+Alt+M).
static APPROVE_HOTKEY: parking_lot::Mutex<Option<String>> = parking_lot::Mutex::new(None);
static APPROVE_WANTED: parking_lot::Mutex<String> = parking_lot::Mutex::new(String::new());
const WM_APP_APPROVE_HOTKEY: u32 = WM_APP + 0x37;
const APPROVE_DEFAULT: &str = "Win+Alt+Y";

/// The shortcut that approves the shown Claude request, when one is registered.
pub fn approve_hotkey() -> Option<String> {
    APPROVE_HOTKEY.lock().clone()
}

fn apply_approve_hotkey(hwnd: HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS;
    let wanted = APPROVE_WANTED.lock().clone();
    let spec = if wanted.trim().is_empty() { APPROVE_DEFAULT.to_string() } else { wanted };
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_APPROVE_ID);
    }
    let registered = parse_hotkey(&spec).and_then(|(mods, vk, name)| unsafe { RegisterHotKey(Some(hwnd), HOTKEY_APPROVE_ID, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, vk).ok().map(|()| name) });
    match &registered {
        Some(name) => super::exit_log(&format!("approve hotkey: {name}")),
        None => super::exit_log(&format!("approve hotkey: none ({spec} is taken by another app or not a shortcut)")),
    }
    *APPROVE_HOTKEY.lock() = registered;
}

pub fn set_approve_hotkey(spec: &str) {
    *APPROVE_WANTED.lock() = spec.to_string();
    let hwnd = HWND_SENTINEL.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            let _ = SendMessageTimeoutW(HWND(hwnd as *mut core::ffi::c_void), WM_APP_APPROVE_HOTKEY, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 1000, None);
        }
    }
}

/// Sets the mute shortcut from Settings and registers it now (waits up to a second for the sentinel thread).
pub fn set_mic_hotkey(spec: &str) {
    *MIC_WANTED.lock() = spec.to_string();
    let hwnd = HWND_SENTINEL.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            let _ = SendMessageTimeoutW(HWND(hwnd as *mut core::ffi::c_void), WM_APP_MIC_HOTKEY, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 1000, None);
        }
    }
}
/// Apply the wanted appbars (`appbar::sync`) on this thread.
const WM_APP_APPBARS: u32 = WM_APP + 0x30;
/// Register (wParam 1) or release (0) Alt+Space on this thread: a hotkey belongs to the thread of its window.
const WM_APP_SEARCH_HOTKEY: u32 = WM_APP + 0x32;

#[derive(Debug, Clone, Copy)]
pub enum SentinelEvent {
    EmergencyRestore,
    SessionEnding,
    /// WM_CLOSE (e.g. a graceful `taskkill`): restore and quit the whole app.
    CloseRequested,
    TaskbarRecreated,
    /// A volume arrived or left (WM_DEVICECHANGE): the USB widget re-lists its drives.
    DevicesChanged,
    /// The laptop panel's brightness changed outside Herzbar (Fn keys, Windows' slider), in percent.
    BrightnessChanged(u32),
    ForegroundChanged(isize),
    /// Alt+Space (`searchHotkey`): open Herzbar search.
    SearchHotkey,
    /// Ctrl+Alt+Shift+B: snapshot Herzbar's state, then open the bug report.
    BugReportHotkey,
    /// Ctrl+Alt+Shift+P: presenting mode on / off.
    PresentingHotkey,
    /// Win+Alt+C: go to the Claude session that has waited longest for Richard (again: the next one).
    SessionHotkey,
    /// Win+Alt+Y: approve the Claude request whose notice is showing (build 164).
    ApproveHotkey,
    /// Win+Alt+M: microphone mute on / off (calls and the default recording device).
    MicHotkey,
    /// Win+Alt+T: the Now capsule's Todoist quick add (Now slot plan, 2026-12-09; built 2026-12-13).
    TaskHotkey,
    /// Win+Alt+N: a new sticky note on the desktop (build 130).
    NoteHotkey,
    /// The foreground input language or IME mode changed (`keyboard_label`).
    KeyboardChanged,
    /// A taskbar window appeared, closed, minimized / restored or changed its title.
    WindowsChanged,
    /// HSHELL_FLASH: this window wants attention (a chat message, a finished task); its app button
    /// highlights until the window is activated.
    Flash(isize),
}

type Callback = Box<dyn Fn(SentinelEvent) + Send + Sync>;

static CALLBACK: OnceCell<Callback> = OnceCell::new();
/// The Keyboard tile's label. No polling (Richard, 2026-12-09): it is re-read once, shortly after Windows reports
/// something that can change it, while a Keyboard tile shows:
///   * the foreground window changed (EVENT_SYSTEM_FOREGROUND, already hooked here);
///   * the input language changed (shell hook HSHELL_LANGUAGE);
///   * a key that switches language or IME mode was released (Shift, Ctrl, Alt, Win, Space, the IME keys), seen
///     through raw input. Raw input is delivered to this window after the fact: it never sits between a key and the
///     app the way a keyboard hook does, and only the key code is looked at.
/// Each event starts a short burst of one-shot reads (`follow_ms`), then nothing until the next event. A CJK keyboard's
/// mode is the IME's own answer at each read (telemetry::ime_native_mode), never cached or guessed: after a lone Shift
/// tap or Ctrl+Space it is read at +40 and +200 ms, and once 2 s after the last key (the app may switch by itself).
static KEYBOARD_LABEL: parking_lot::Mutex<String> = parking_lot::Mutex::new(String::new());
const KEYBOARD_TIMER: usize = 0x4B42;
/// After an event, reads at these times (ms after it), then nothing until the next event. Several, because an app
/// applies its saved input language only once it handles its own activation: a Qt app such as WeChat can take a
/// while, and a single early read kept ENG (Richard, 2026-12-09, Alt+Tab into WeChat).
static KEYBOARD_STEP: AtomicU8 = AtomicU8::new(0);
static KEYBOARD_BURST: AtomicU8 = AtomicU8::new(0);
/// One read this long after the last key, whatever it was (the safety net).
const KEYBOARD_IDLE_TIMER: usize = 0x4B43;
const KEYBOARD_IDLE_MS: u32 = 2_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Burst {
    /// A lone Shift tap / Ctrl+Space: the IME has switched by the first read.
    Tap = 0,
    /// Win+Space, HSHELL_LANGUAGE, a pick in the tile's list.
    Language = 1,
    /// Another window in front: its saved language and mode apply only once it handles its own activation.
    Foreground = 2,
}

/// The burst's reads, in ms after the event.
fn follow_ms(burst: Burst) -> &'static [u32] {
    match burst {
        Burst::Tap => &[40, 200],
        Burst::Language => &[40, 200, 600],
        Burst::Foreground => &[40, 200, 600, 2_500],
    }
}

fn current_burst() -> Burst {
    match KEYBOARD_BURST.load(Ordering::SeqCst) {
        0 => Burst::Tap,
        1 => Burst::Language,
        _ => Burst::Foreground,
    }
}

/// A new burst of reads after an event.
fn keyboard_event(hwnd: HWND, burst: Burst) {
    if !keyboard_watched() {
        return;
    }
    KEYBOARD_STEP.store(0, Ordering::SeqCst);
    KEYBOARD_BURST.store(burst as u8, Ordering::SeqCst);
    schedule_keyboard_read(hwnd, follow_ms(burst)[0]);
}
/// winuser.h: HSHELL_LANGUAGE.
const HSHELL_LANGUAGE: usize = 8;

/// Something switched the keyboard from inside Herzbar (the tile's list): read once.
pub fn keyboard_nudge() {
    let hwnd = HWND_SENTINEL.load(Ordering::SeqCst);
    if hwnd != 0 {
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut core::ffi::c_void)), WM_APP_KEYBOARD_NUDGE, WPARAM(1), LPARAM(0)) };
    }
}

fn keyboard_watched() -> bool {
    !KEYBOARD_WATCHERS.lock().is_empty()
}

/// Show a keyboard label on the tile if it differs from the last one.
fn publish_keyboard(label: String) {
    let changed = {
        let mut last = KEYBOARD_LABEL.lock();
        let changed = *last != label;
        *last = label;
        changed
    };
    if changed {
        dispatch(SentinelEvent::KeyboardChanged);
    }
}


/// One read soon (coalesces a burst of events into one).
fn schedule_keyboard_read(hwnd: HWND, ms: u32) {
    unsafe {
        SetTimer(Some(hwnd), KEYBOARD_TIMER, ms, None);
    }
}

/// Keys after whose release the input language or IME mode may have changed.
pub fn switches_input(vkey: u16) -> bool {
    matches!(
        vkey,
        0x10 | 0xA0 | 0xA1 // Shift
            | 0x11 | 0xA2 | 0xA3 // Ctrl
            | 0x12 | 0xA4 | 0xA5 // Alt
            | 0x5B | 0x5C // Win
            | 0x20 // Space (Win+Space, Ctrl+Space)
            | 0x14 // Caps Lock (some IMEs switch on it)
            | 0x15 | 0x16 | 0x17 | 0x18 | 0x19 | 0x1A | 0x1C | 0x1D | 0x1E | 0x1F // IME keys
            | 0xF0..=0xF6 // OEM IME keys
    )
}

/// Raw keyboard input to this window while a Keyboard tile shows (RIDEV_INPUTSINK: also in the background).
fn raw_keyboard(hwnd: HWND, on: bool) {
    use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_INPUTSINK, RIDEV_REMOVE, RegisterRawInputDevices};
    let device = RAWINPUTDEVICE {
        usUsagePage: 0x01,
        usUsage: 0x06, // keyboard
        dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if on { hwnd } else { HWND::default() },
    };
    if let Err(err) = unsafe { RegisterRawInputDevices(&[device], std::mem::size_of::<RAWINPUTDEVICE>() as u32) } {
        eprintln!("[lucent] raw keyboard input {}: {err}", if on { "on" } else { "off" });
    }
}

/// A lone Shift tap or Ctrl+Space: the keys that flip a Chinese IME between 中 and 英 (Microsoft Pinyin's defaults).
/// Seen from raw input; it only says when to read the IME (two quick reads), the label is always the IME's own
/// answer. Pure, unit tested.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ModeTap {
    /// Shift went down at (ms) and nothing else was pressed since.
    shift: Option<(u64, bool)>,
    ctrl: bool,
}

/// A Shift tap longer than this is a hold, not a toggle.
const TAP_MAX_MS: u64 = 500;

impl ModeTap {
    /// One raw key event; true when it toggles the IME mode.
    pub fn key(&mut self, vk: u16, down: bool, now_ms: u64) -> bool {
        let shift = matches!(vk, 0x10 | 0xA0 | 0xA1);
        let ctrl = matches!(vk, 0x11 | 0xA2 | 0xA3);
        if shift {
            if down {
                if self.shift.is_none() {
                    self.shift = Some((now_ms, !self.ctrl));
                }
                return false;
            }
            let tap = self.shift.take().is_some_and(|(at, lone)| lone && now_ms.saturating_sub(at) <= TAP_MAX_MS);
            return tap;
        }
        if ctrl {
            self.ctrl = down;
            if down {
                if let Some((at, _)) = self.shift {
                    self.shift = Some((at, false));
                }
            }
            return false;
        }
        if down {
            if let Some((at, _)) = self.shift {
                self.shift = Some((at, false));
            }
            return vk == 0x20 && self.ctrl && self.shift.is_none();
        }
        false
    }
}

static MODE_TAP: parking_lot::Mutex<ModeTap> = parking_lot::Mutex::new(ModeTap { shift: None, ctrl: false });

/// The key of a WM_INPUT and whether it went down.
fn raw_key(lparam: LPARAM) -> Option<(u16, bool)> {
    use windows::Win32::UI::Input::{GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEKEYBOARD};
    const RI_KEY_BREAK: u16 = 1;
    let mut raw = RAWINPUT::default();
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    let got = unsafe {
        GetRawInputData(HRAWINPUT(lparam.0 as *mut core::ffi::c_void), RID_INPUT, Some(&mut raw as *mut RAWINPUT as *mut core::ffi::c_void), &mut size, std::mem::size_of::<RAWINPUTHEADER>() as u32)
    };
    if got == u32::MAX || got == 0 || raw.header.dwType != RIM_TYPEKEYBOARD.0 {
        return None;
    }
    let kb = unsafe { raw.data.keyboard };
    Some((kb.VKey, kb.Flags & RI_KEY_BREAK == 0))
}

#[allow(dead_code)]
/// The released key of a WM_INPUT, if it was a key release.
fn released_key(lparam: LPARAM) -> Option<u16> {
    use windows::Win32::UI::Input::{GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEKEYBOARD};
    const RI_KEY_BREAK: u16 = 1;
    let mut raw = RAWINPUT::default();
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    let got = unsafe {
        GetRawInputData(HRAWINPUT(lparam.0 as *mut core::ffi::c_void), RID_INPUT, Some(&mut raw as *mut RAWINPUT as *mut core::ffi::c_void), &mut size, std::mem::size_of::<RAWINPUTHEADER>() as u32)
    };
    if got == u32::MAX || got == 0 || raw.header.dwType != RIM_TYPEKEYBOARD.0 {
        return None;
    }
    let kb = unsafe { raw.data.keyboard };
    (kb.Flags & RI_KEY_BREAK != 0).then_some(kb.VKey)
}
/// Start (wParam 1) or stop (0) the keyboard watcher on this thread: only while a Keyboard tile shows.
const WM_APP_KEYBOARD_WATCH: u32 = WM_APP + 0x34;
/// The foreground changed: re-read the keyboard label once (posted from the WinEvent callback).
const WM_APP_KEYBOARD_NUDGE: u32 = WM_APP + 0x35;
static KEYBOARD_WATCHERS: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());

/// A window shows a Keyboard tile (`on`) or stopped showing one: the event-driven watcher (raw keys, language and foreground events) runs only while one does.
pub fn set_keyboard_watch(label: &str, on: bool) {
    let any = {
        let mut w = KEYBOARD_WATCHERS.lock();
        w.retain(|l| l != label);
        if on {
            w.push(label.to_string());
        }
        !w.is_empty()
    };
    let hwnd = HWND_SENTINEL.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut core::ffi::c_void)), WM_APP_KEYBOARD_WATCH, WPARAM(any as usize), LPARAM(0));
        }
    }
}

/// The watcher's last label, without reading anything.
pub fn keyboard_label_cached() -> String {
    KEYBOARD_LABEL.lock().clone()
}

/// The last label the watcher saw ("ENG", "中"); empty before its first tick.
pub fn keyboard_label() -> String {
    let now = KEYBOARD_LABEL.lock().clone();
    if now.is_empty() { super::telemetry::keyboard_layout() } else { now }
}
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);
static SHELLHOOK_MSG: AtomicU32 = AtomicU32::new(0);
/// winuser.h: HSHELL_REDRAW | HSHELL_HIGHBIT.
const HSHELL_FLASH: usize = 0x8006;

/// Shell notifications that change what the app strip shows: a taskbar window created (1) or destroyed (2), minimized
/// or restored (5, HSHELL_GETMINRECT), retitled (6, HSHELL_REDRAW). The strip re-lists on them instead of every 1.5 s.
pub fn shell_changes_windows(code: usize) -> bool {
    matches!(code, 1 | 2 | 5 | 6)
}
static LAST_EXTERNAL_FOREGROUND: AtomicIsize = AtomicIsize::new(0);
/// 0: not registered, 1: Ctrl+Alt+G, 2: Ctrl+Alt+Shift+G.
static GROUP_HOTKEY: AtomicU8 = AtomicU8::new(0);

/// The key that summons the arranged group, as registered ("" when both spellings were taken).
pub fn group_hotkey() -> &'static str {
    match GROUP_HOTKEY.load(Ordering::SeqCst) {
        1 => "Ctrl+Alt+G",
        2 => "Ctrl+Alt+Shift+G",
        _ => "",
    }
}
/// Sentinel thread id (0 = not running), for `stop`.
static THREAD_ID: AtomicU32 = AtomicU32::new(0);
/// The sentinel window (0 = not running yet), for messages from other threads.
static HWND_SENTINEL: AtomicIsize = AtomicIsize::new(0);

/// The sentinel's window (0 before it is up): a window of Herzbar's own that is always there.
pub fn window() -> isize {
    HWND_SENTINEL.load(Ordering::SeqCst)
}
/// `searchHotkey` as last set, applied by the sentinel once it runs.
static SEARCH_WANTED: AtomicBool = AtomicBool::new(false);
/// 0 off, 1 registered, 2 another program holds Alt+Space (PowerToys Run, a launcher).
static SEARCH_STATE: AtomicU8 = AtomicU8::new(0);

/// Let the sentinel thread apply the wanted appbars (no-op until it runs; it syncs once at start).
pub fn post_appbar_sync() {
    let hwnd = HWND_SENTINEL.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut core::ffi::c_void)), WM_APP_APPBARS, WPARAM(0), LPARAM(0));
        }
    }
}

/// Register or release Alt+Space now (waits up to a second for the sentinel thread). See `search_hotkey_status`.
pub fn set_search_hotkey(on: bool) {
    SEARCH_WANTED.store(on, Ordering::SeqCst);
    let hwnd = HWND_SENTINEL.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            let _ = SendMessageTimeoutW(HWND(hwnd as *mut core::ffi::c_void), WM_APP_SEARCH_HOTKEY, WPARAM(on as usize), LPARAM(0), SMTO_ABORTIFHUNG, 1000, None);
        }
    }
}

/// "off" | "on" | "taken" (another program registered Alt+Space first).
pub fn search_hotkey_status() -> &'static str {
    match SEARCH_STATE.load(Ordering::SeqCst) {
        1 => "on",
        2 => "taken",
        _ => "off",
    }
}

/// Sentinel thread: (re-)register Alt+Space, or release it. NOREPEAT: holding the keys opens search once.
fn apply_search_hotkey(hwnd: HWND, on: bool) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_SEARCH_ID);
    }
    let state = match on {
        false => 0,
        true if unsafe { RegisterHotKey(Some(hwnd), HOTKEY_SEARCH_ID, MOD_ALT | MOD_NOREPEAT, VK_SPACE.0 as u32) }.is_ok() => 1,
        true => 2,
    };
    SEARCH_STATE.store(state, Ordering::SeqCst);
}

/// Last foreground window that does not belong to lucent.
pub fn last_external_foreground() -> isize {
    LAST_EXTERNAL_FOREGROUND.load(Ordering::SeqCst)
}

fn dispatch(event: SentinelEvent) {
    if let Some(cb) = CALLBACK.get() {
        cb(event);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_RESTORE_ID => {
            taskbar::restore();
            dispatch(SentinelEvent::EmergencyRestore);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_REPORT_ID => {
            dispatch(SentinelEvent::BugReportHotkey);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_PRESENT_ID => {
            dispatch(SentinelEvent::PresentingHotkey);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_APPROVE_ID => {
            dispatch(SentinelEvent::ApproveHotkey);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_SESSION_ID => {
            dispatch(SentinelEvent::SessionHotkey);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_MIC_ID => {
            dispatch(SentinelEvent::MicHotkey);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_TASK_ID => {
            dispatch(SentinelEvent::TaskHotkey);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_GROUP_ID => {
            // Off this thread: bringing windows forward waits on other apps.
            let _ = std::thread::Builder::new().name("herzbar-group-summon".into()).spawn(|| {
                if let Err(e) = super::tile::summon() {
                    super::exit_log(&format!("arrange: group hotkey: {e}"));
                }
            });
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_NOTE_ID => {
            dispatch(SentinelEvent::NoteHotkey);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_SEARCH_ID => {
            dispatch(SentinelEvent::SearchHotkey);
            LRESULT(0)
        }
        WM_APP_APPBARS => {
            super::appbar::sync();
            LRESULT(0)
        }
        WM_INPUT => {
            if let Some((vk, down)) = raw_key(lparam) {
                let now_ms = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
                if MODE_TAP.lock().key(vk, down, now_ms) {
                    keyboard_event(hwnd, Burst::Tap);
                } else if !down && switches_input(vk) && !matches!(vk, 0x10 | 0xA0 | 0xA1 | 0x11 | 0xA2 | 0xA3) {
                    // Win+Space, Alt+Shift, Caps Lock, the IME keys. A plain Shift / Ctrl release is a modifier.
                    keyboard_event(hwnd, Burst::Language);
                }
                if !down && keyboard_watched() {
                    unsafe {
                        SetTimer(Some(hwnd), KEYBOARD_IDLE_TIMER, KEYBOARD_IDLE_MS, None);
                    }
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_APP_KEYBOARD_NUDGE => {
            // wParam 1: a pick in the tile's list; 0: a foreground change.
            keyboard_event(hwnd, if wparam.0 == 0 { Burst::Foreground } else { Burst::Language });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == KEYBOARD_TIMER => {
            // One-shot.
            let _ = unsafe { KillTimer(Some(hwnd), KEYBOARD_TIMER) };
            let label = super::telemetry::keyboard_layout();
            let step = KEYBOARD_STEP.fetch_add(1, Ordering::SeqCst) as usize + 1;
            let follow = follow_ms(current_burst());
            if let Some(next) = follow.get(step) {
                schedule_keyboard_read(hwnd, next - follow[step - 1]);
            } else if step == follow.len() {
                // The burst's last read, in the diagnostics log: what Herzbar saw, to compare with the app's own.
                crate::diagnostics::action("keyboard", &super::telemetry::keyboard_probe(&label));
            }
            publish_keyboard(label);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == KEYBOARD_IDLE_TIMER => {
            let _ = unsafe { KillTimer(Some(hwnd), KEYBOARD_IDLE_TIMER) };
            publish_keyboard(super::telemetry::keyboard_layout());
            LRESULT(0)
        }
        WM_APP_KEYBOARD_WATCH => {
            if wparam.0 != 0 {
                // Fresh at once: the label may have changed while nobody watched.
                *KEYBOARD_LABEL.lock() = String::new();
                raw_keyboard(hwnd, true);
                KEYBOARD_STEP.store(0, Ordering::SeqCst);
                KEYBOARD_BURST.store(Burst::Language as u8, Ordering::SeqCst);
                schedule_keyboard_read(hwnd, 1);
            } else {
                raw_keyboard(hwnd, false);
                let _ = unsafe { KillTimer(Some(hwnd), KEYBOARD_TIMER) };
                let _ = unsafe { KillTimer(Some(hwnd), KEYBOARD_IDLE_TIMER) };
            }
            LRESULT(0)
        }
        WM_APP_APPROVE_HOTKEY => {
            apply_approve_hotkey(hwnd);
            LRESULT(0)
        }
        WM_APP_MIC_HOTKEY => {
            apply_mic_hotkey(hwnd);
            LRESULT(0)
        }
        WM_APP_SEARCH_HOTKEY => {
            apply_search_hotkey(hwnd, wparam.0 != 0);
            LRESULT(0)
        }
        WM_QUERYENDSESSION => {
            taskbar::restore();
            dispatch(SentinelEvent::SessionEnding);
            LRESULT(1)
        }
        WM_ENDSESSION => {
            taskbar::restore();
            LRESULT(0)
        }
        WM_DEVICECHANGE if matches!(wparam.0 as u32, DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE) => {
            dispatch(SentinelEvent::DevicesChanged);
            LRESULT(1)
        }
        WM_POWERBROADCAST if wparam.0 as u32 == PBT_POWERSETTINGCHANGE && lparam.0 != 0 => {
            let setting = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
            if setting.PowerSetting == brightness::VIDEO_CURRENT_BRIGHTNESS && setting.DataLength >= 4 {
                let value = unsafe { std::ptr::read_unaligned(setting.Data.as_ptr() as *const u32) };
                dispatch(SentinelEvent::BrightnessChanged(value.min(100)));
            } else if setting.PowerSetting == GUID_SESSION_DISPLAY_STATUS && setting.DataLength >= 4 {
                super::presence::display_status(unsafe { std::ptr::read_unaligned(setting.Data.as_ptr() as *const u32) });
            }
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            match wparam.0 as u32 {
                WTS_SESSION_LOCK => super::presence::session_locked(true),
                WTS_SESSION_UNLOCK | WTS_SESSION_LOGON => super::presence::session_locked(false),
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            taskbar::restore();
            dispatch(SentinelEvent::CloseRequested);
            LRESULT(0)
        }
        _ => {
            let created = TASKBAR_CREATED_MSG.load(Ordering::SeqCst);
            if created != 0 && msg == created {
                dispatch(SentinelEvent::TaskbarRecreated);
                return LRESULT(0);
            }
            let shell = SHELLHOOK_MSG.load(Ordering::SeqCst);
            if shell != 0 && msg == shell {
                if wparam.0 == HSHELL_LANGUAGE {
                    keyboard_event(hwnd, Burst::Language);
                } else if wparam.0 == HSHELL_FLASH {
                    dispatch(SentinelEvent::Flash(lparam.0));
                } else if shell_changes_windows(wparam.0) {
                    // A new title (6) changes no window's place, and a busy terminal sends it every second.
                    if wparam.0 != 6 {
                        super::window_manager::notify_windows_changed();
                    }
                    dispatch(SentinelEvent::WindowsChanged);
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

unsafe extern "system" fn foreground_hook(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // OBJID_WINDOW == 0; WINEVENT_SKIPOWNPROCESS already filters lucent's own windows.
    if id_object == 0 && !hwnd.is_invalid() {
        let prev = LAST_EXTERNAL_FOREGROUND.swap(hwnd.0 as isize, Ordering::SeqCst);
        super::tile::on_foreground(prev, hwnd.0 as isize);
        super::notification_center::on_foreground(hwnd);
        dispatch(SentinelEvent::ForegroundChanged(hwnd.0 as isize));
        let me = HWND_SENTINEL.load(Ordering::SeqCst);
        if me != 0 {
            let _ = unsafe { PostMessageW(Some(HWND(me as *mut core::ffi::c_void)), WM_APP_KEYBOARD_NUDGE, WPARAM(0), LPARAM(0)) };
        }
    }
}

/// End the sentinel's message loop (app exit). Restoration never depends on it: every exit path
/// restores the taskbar itself.
pub fn stop() {
    let tid = THREAD_ID.swap(0, Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

/// Spawn the sentinel thread. If the hotkey is already owned by another program the failure is
/// logged and the rest of the sentinel (session-end + Explorer restart handling) still runs.
pub fn start(callback: Callback) {
    let _ = CALLBACK.set(callback);
    std::thread::Builder::new()
        .name("lucent-sentinel".into())
        .spawn(|| unsafe {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            let class_name = w!("LucentSentinelWindow");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: instance.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassW(&wc);
            TASKBAR_CREATED_MSG.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::SeqCst);

            // A real top-level window: HWND_MESSAGE windows do not receive WM_QUERYENDSESSION or
            // broadcast messages such as TaskbarCreated. It is *visible* (1x1, fully transparent,
            // off-screen, click-through, never activated) so a graceful `taskkill` still has a
            // window to send WM_CLOSE to while the dock and toast are hidden behind a fullscreen app.
            let hwnd = match CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
                class_name,
                w!("lucent sentinel"),
                WS_POPUP,
                -32000,
                -32000,
                1,
                1,
                None,
                None,
                Some(instance.into()),
                None,
            ) {
                Ok(h) => h,
                Err(err) => {
                    eprintln!("[lucent] sentinel window creation failed: {err}");
                    return;
                }
            };

            crate::win32::dwm_guard::trace("sentinel create", hwnd.0 as isize);
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            // The shell's window notifications (the hidden taskbar no longer shows a flashing app).
            SHELLHOOK_MSG.store(RegisterWindowMessageW(w!("SHELLHOOK")), Ordering::SeqCst);
            if !RegisterShellHookWindow(hwnd).as_bool() {
                eprintln!("[lucent] RegisterShellHookWindow failed: no attention highlights");
            }

            if let Err(err) = RegisterHotKey(
                Some(hwnd),
                HOTKEY_RESTORE_ID,
                MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
                u32::from(b'R'),
            ) {
                eprintln!("[lucent] could not register Ctrl+Alt+Shift+R: {err}");
            }
            // Bug report: snapshot taken on the press, before anything opens (a glitch is still on screen).
            if let Err(err) = RegisterHotKey(Some(hwnd), HOTKEY_REPORT_ID, MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, u32::from(b'B')) {
                eprintln!("[lucent] could not register Ctrl+Alt+Shift+B: {err}");
            }
            if keyboard_watched() {
                raw_keyboard(hwnd, true);
                schedule_keyboard_read(hwnd, 1);
            }
            if let Err(err) = RegisterHotKey(Some(hwnd), HOTKEY_PRESENT_ID, MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, u32::from(b'P')) {
                eprintln!("[lucent] could not register Ctrl+Alt+Shift+P: {err}");
            }
            // Richard, 2026-12-10: « no matter how many dots … i might need a few tries to know which one truly needs me ».
            if let Err(err) = RegisterHotKey(Some(hwnd), HOTKEY_SESSION_ID, MOD_WIN | MOD_ALT | MOD_NOREPEAT, u32::from(b'C')) {
                eprintln!("[lucent] could not register Win+Alt+C: {err}");
                super::exit_log(&format!("Win+Alt+C (next Claude session) not registered: {err}"));
            }
            apply_mic_hotkey(hwnd);
            apply_approve_hotkey(hwnd);
            // Quick add a task from anywhere: the first free of these (logged, like the mic key).
            for (mods, name) in [(MOD_WIN | MOD_ALT, "Win+Alt+T"), (MOD_CONTROL | MOD_ALT | MOD_SHIFT, "Ctrl+Alt+Shift+T")] {
                if RegisterHotKey(Some(hwnd), HOTKEY_TASK_ID, mods | MOD_NOREPEAT, u32::from(b'T')).is_ok() {
                    super::exit_log(&format!("quick add hotkey: {name}"));
                    break;
                }
            }
            // The arranged group (build 184): one key brings the Claude windows up together.
            let mut group_key = "none (both taken by other apps)";
            for (mods, name) in [(MOD_CONTROL | MOD_ALT, "Ctrl+Alt+G"), (MOD_CONTROL | MOD_ALT | MOD_SHIFT, "Ctrl+Alt+Shift+G")] {
                if RegisterHotKey(Some(hwnd), HOTKEY_GROUP_ID, mods | MOD_NOREPEAT, u32::from(b'G')).is_ok() {
                    group_key = name;
                    break;
                }
            }
            GROUP_HOTKEY.store(match group_key { "Ctrl+Alt+G" => 1, "Ctrl+Alt+Shift+G" => 2, _ => 0 }, Ordering::SeqCst);
            super::exit_log(&format!("arranged group hotkey: {group_key}"));
            for (mods, name) in [(MOD_WIN | MOD_ALT, "Win+Alt+N"), (MOD_CONTROL | MOD_ALT | MOD_SHIFT, "Ctrl+Alt+Shift+N")] {
                if RegisterHotKey(Some(hwnd), HOTKEY_NOTE_ID, mods | MOD_NOREPEAT, u32::from(b'N')).is_ok() {
                    super::exit_log(&format!("new note hotkey: {name}"));
                    break;
                }
            }

            // Out of context: Windows posts the event to this thread's queue, nothing is loaded
            // into other processes.
            let hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_hook),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);
            HWND_SENTINEL.store(hwnd.0 as isize, Ordering::SeqCst);
            // Whatever was asked before this thread ran: Alt+Space and the reserved bands.
            apply_search_hotkey(hwnd, SEARCH_WANTED.load(Ordering::SeqCst));
            super::appbar::sync();
            // Laptop panel brightness pushed by Windows (Fn keys): no polling. Desktops never send it.
            let brightness_note = RegisterPowerSettingNotification(HANDLE(hwnd.0), &brightness::VIDEO_CURRENT_BRIGHTNESS, DEVICE_NOTIFY_WINDOW_HANDLE).ok();
            // Lock and display-off, for the loops that rest while nobody can see the bar (presence.rs). A failed
            // registration only means never counting as away.
            let display_note = RegisterPowerSettingNotification(HANDLE(hwnd.0), &GUID_SESSION_DISPLAY_STATUS, DEVICE_NOTIFY_WINDOW_HANDLE).ok();
            let session_note = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION).is_ok();

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // `stop` (app exit): the hook, the hotkey and the window are released on this thread.
            for note in [brightness_note, display_note].into_iter().flatten() {
                let _ = UnregisterPowerSettingNotification(note);
            }
            if session_note {
                let _ = WTSUnRegisterSessionNotification(hwnd);
            }
            if !hook.is_invalid() {
                let _ = UnhookWinEvent(hook);
            }
            HWND_SENTINEL.store(0, Ordering::SeqCst);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_RESTORE_ID);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_SEARCH_ID);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_REPORT_ID);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_PRESENT_ID);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_SESSION_ID);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_APPROVE_ID);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_MIC_ID);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_TASK_ID);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_NOTE_ID);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_GROUP_ID);
            let _ = DestroyWindow(hwnd);
        })
        .expect("spawn sentinel thread");
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_mute_shortcut_is_one_key_with_a_modifier() {
        use super::parse_hotkey;
        assert_eq!(parse_hotkey("ctrl + alt + f9"), Some((3, 0x78, "Ctrl+Alt+F9".to_string())));
        assert_eq!(parse_hotkey("Win+Alt+M"), Some((9, u32::from(b'M'), "Win+Alt+M".to_string())));
        assert_eq!(parse_hotkey("Shift+Ctrl+1"), Some((6, u32::from(b'1'), "Ctrl+Shift+1".to_string())));
        assert_eq!(parse_hotkey("F13"), Some((0, 0x7C, "F13".to_string())));
        // Nothing that fires while typing, and nothing that is not one key.
        for bad in ["", "M", "Shift+M", "F9", "Ctrl", "Ctrl+A+B", "Ctrl+Space", "Ctrl+F25"] {
            assert_eq!(parse_hotkey(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_lone_shift_tap_or_ctrl_space_flips_the_mode() {
        use super::ModeTap;
        let mut t = ModeTap::default();
        assert!(!t.key(0x10, true, 0));
        assert!(t.key(0x10, false, 120), "lone tap");
        // Shift+A: a capital, not a toggle.
        assert!(!t.key(0x10, true, 1000));
        assert!(!t.key(0x41, true, 1050));
        assert!(!t.key(0x41, false, 1080));
        assert!(!t.key(0x10, false, 1100));
        // Held too long.
        assert!(!t.key(0x10, true, 2000));
        assert!(!t.key(0x10, false, 2700));
        // Auto-repeat while held keeps the first press time.
        assert!(!t.key(0x10, true, 3000));
        assert!(!t.key(0x10, true, 3300));
        assert!(t.key(0x10, false, 3400));
        // Ctrl+Space.
        assert!(!t.key(0x11, true, 4000));
        assert!(t.key(0x20, true, 4050));
        assert!(!t.key(0x20, false, 4100));
        assert!(!t.key(0x11, false, 4150));
        // Ctrl+Shift (a language switch shortcut) is not a Shift tap.
        assert!(!t.key(0x11, true, 5000));
        assert!(!t.key(0x10, true, 5010));
        assert!(!t.key(0x10, false, 5100));
        assert!(!t.key(0x11, false, 5120));
        // Shift down, then Ctrl, then Shift up: not a tap.
        assert!(!t.key(0x10, true, 6000));
        assert!(!t.key(0x11, true, 6010));
        assert!(!t.key(0x10, false, 6050));
    }

    #[test]
    fn only_switching_keys_trigger_a_keyboard_read() {
        for vk in [0x10u16, 0xA0, 0xA3, 0x5B, 0x20, 0x15, 0xF3] {
            assert!(super::switches_input(vk), "{vk:#x}");
        }
        for vk in [0x41u16, 0x30, 0x0D, 0x08, 0x70] {
            assert!(!super::switches_input(vk), "{vk:#x}");
        }
    }

    #[test]
    fn only_window_lifecycle_shell_codes_refresh_the_strip() {
        for code in [1, 2, 5, 6] {
            assert!(super::shell_changes_windows(code), "{code}");
        }
        for code in [4, 0x8004, 0x8006, 3, 13] {
            assert!(!super::shell_changes_windows(code), "{code}");
        }
    }
}
