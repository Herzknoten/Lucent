//! Notification-area apps behind the dock's « Afficher les icônes cachées » chevron.
//!
//! **Silent enumeration**: the Windows tray / overflow UI is never shown, focused or clicked:
//! 1. Windows 11 records every app that ever showed a tray icon under
//!    `HKCU\Control Panel\NotifyIconSettings\<id>` (`ExecutablePath`, possibly prefixed with a
//!    Known Folder GUID, `InitialTooltip`, `IsPromoted`, `IconSnapshot`). An entry is live when
//!    its executable is running. lucent's own entry is listed too (`is_self`).
//! 2. UI Automation (`TreeScope_Descendants`) reads `NotifyItemIcon`s from `Shell_TrayWnd` and the
//!    overflow (`TopLevelWindowForOverflowXamlIsland`) **only when Windows already exposes them**
//!    (taskbar on screen, flyout opened by the user): live names, and with the overflow open,
//!    running apps without a live icon drop out for a while (`ABSENT_TTL`). Windows does not expose
//!    the tray XAML while the taskbar is hidden, and never builds the overflow tree until it opens.
//! 3. Windows 10 (and Windows 11 before `NotifyIconSettings`): the same history in Explorer's
//!    `TrayNotify\IconStreams` registry value (`parse_icon_streams`). Explorer writes it back when
//!    it exits, so an app seen for the very first time joins the list after the next sign-in.
//!    Herzbar never reads another process's memory: registry, process list and UIA only.
//!
//! Icons: what the app shows right now when `tray_live` heard it, else the executable's (SHGetFileInfo, bounded LRU), else one of the app's window icons
//! (WM_GETICON / GCLP_HICON), else the shell's `IconSnapshot`; with none the dock draws a fallback
//! glyph; an item is never dropped for lack of an icon.
//!
//! **Actions** act on the application, never on the shell:
//! * Open: restore + focus the app's main window; else a silent UIA Invoke when the item happens
//!   to be exposed (no cursor, no reveal); else the shell's own left click posted to the app's tray
//!   host window when its framework is known (WinForms, WPF, Qt, Electron: `tray_host`), counted only once
//!   a window of the app shows; else relaunch the executable from its own folder (single-instance tray apps surface their window); else show its
//!   hidden window.
//! * Quit: `WM_CLOSE` to every top-level window of the app's processes, then, once no visible
//!   window remains, terminate what is still running (a visible "save changes?" prompt is left alone).
//! * Menu (right click): the same post to a known framework's host window; any other app is asked once what its icon
//!   answers to and remembered (`tray_learn`); Herzbar's own menu only when that fails too.
//! lucent's own entry is handled by the dock (Settings modal / restore-and-quit).
//!
//! UIA objects live only on a per-call worker thread that initializes COM itself (invariant 5).

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Serialize;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_VALUE_TYPE, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
    RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern,
    TreeScope_Descendants, UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId,
};
use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, FindWindowW, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindow, GetWindowLongW, SetForegroundWindow,
    GetWindowRect, GetWindowTextLengthW, IsIconic, IsWindowVisible, PostMessageW, SW_RESTORE, SW_SHOW, ShowWindow, WM_APP, WM_CLOSE,
    WM_CONTEXTMENU, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_USER, WS_CAPTION, WS_EX_TOOLWINDOW,
    HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, WS_EX_TOPMOST,
};
use windows::core::{BOOL, GUID, PCWSTR, PWSTR, w};

use super::{apps_enum, from_wide, wide};

const SETTINGS_KEY: &str = r"Control Panel\NotifyIconSettings";
const STREAMS_KEY: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\TrayNotify";
/// `IconStreams` layout (Windows 7 – 10): a 20-byte header, then fixed-size records that start with
/// the executable path (264 UTF-16 units, ROT13) followed by the visibility DWORD (2 = always shown).
const STREAM_HEADER: usize = 20;
const STREAM_RECORD: usize = 1640;
const STREAM_PATH: usize = 528;
/// A running app the live tray tree showed without an icon stays out of the list this long.
const ABSENT_TTL: Duration = Duration::from_secs(10 * 60);
/// How long Quit waits for the windows to close before terminating what is left.
const QUIT_GRACE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrayIcon {
    /// NotifyIconSettings sub-key (stable across restarts), or `is:<exe>` from IconStreams (Windows 10).
    pub id: String,
    pub name: String,
    pub exe: String,
    /// What `settings.trayPinned` remembers it by: `app_search::stable_key(exe)`, the same after a Store update
    /// moved the exe to a new version folder. Empty when there is no exe (the bar then uses `name:<name>`).
    pub key: String,
    /// PNG data URL; None = the dock draws its fallback glyph.
    pub icon_png: Option<String>,
    /// What Windows shows on hover right now, when the app said it since `tray_live` listens.
    pub tip: Option<String>,
    /// Lives in the "hidden icons" overflow rather than on the taskbar.
    pub is_hidden_overflow: bool,
    /// Anti-cheat programs are never closed from here (Richard, 2026-12-22).
    pub can_quit: bool,
    /// lucent's own tray entry (the dock handles Open / Settings / Quit itself).
    pub is_self: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    /// The app's main window to the front (lucent's own Settings are opened by the dock).
    Settings,
    Quit,
    /// The app's own tray menu (its right click), as the shell would deliver it.
    Menu,
}

impl Action {
    pub fn parse(s: &str) -> Option<Action> {
        match s {
            "open" => Some(Action::Open),
            "settings" => Some(Action::Settings),
            "quit" => Some(Action::Quit),
            "menu" => Some(Action::Menu),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    /// A main window was restored / focused.
    Focused,
    /// The tray item itself was invoked (silent UIA Invoke).
    Invoked,
    /// The executable was started again (single-instance apps surface their window).
    Launched,
    /// The app's hidden main window was shown.
    Shown,
    /// Every process exited after WM_CLOSE.
    Closed,
    /// Windows were closed, the background process was terminated.
    Terminated,
    /// A window is still visible after WM_CLOSE (e.g. a "save changes?" prompt): left to the user.
    StillOpen,
}

// ---------------------------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------------------------

/// `{GUID}\rest` -> (GUID, rest). Plain paths -> None.
pub fn split_known_folder(path: &str) -> Option<(GUID, &str)> {
    let rest = path.strip_prefix('{')?;
    let end = rest.find('}')?;
    let hex: String = rest[..end].chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 {
        return None;
    }
    let value = u128::from_str_radix(&hex, 16).ok()?;
    Some((GUID::from_u128(value), rest[end + 1..].trim_start_matches('\\')))
}

fn rot13(c: u16) -> u16 {
    match c {
        0x41..=0x5A => (c - 0x41 + 13) % 26 + 0x41,
        0x61..=0x7A => (c - 0x61 + 13) % 26 + 0x61,
        _ => c,
    }
}

/// `(executable path, always shown on the taskbar)` of every `IconStreams` record. A blob without
/// the known layout, or a record whose path is not a path, yields nothing rather than garbage.
pub fn parse_icon_streams(blob: &[u8]) -> Vec<(String, bool)> {
    if blob.len() < STREAM_HEADER || (blob.len() - STREAM_HEADER) % STREAM_RECORD != 0 {
        return Vec::new();
    }
    blob[STREAM_HEADER..]
        .chunks_exact(STREAM_RECORD)
        .filter_map(|record| {
            let units: Vec<u16> = record[..STREAM_PATH].chunks_exact(2).map(|c| rot13(u16::from_le_bytes([c[0], c[1]]))).collect();
            let path = from_wide(&units);
            let absolute = path.get(1..3) == Some(":\\") || split_known_folder(&path).is_some();
            let visibility = u32::from_le_bytes(record[STREAM_PATH..STREAM_PATH + 4].try_into().ok()?);
            absolute.then_some((path, visibility == 2))
        })
        .collect()
}

fn fold(s: &str) -> String {
    super::app_search::fold(s.trim())
}

/// How well a UIA tray item name ("Riot Client", " Discord", "AMD Software: Adrenalin Edition\n…")
/// matches one of an entry's names. 0 = no match.
pub fn match_score(candidates: &[String], uia_name: &str) -> u32 {
    let item = fold(uia_name.lines().next().unwrap_or(""));
    if item.is_empty() {
        return 0;
    }
    let mut best = 0;
    for c in candidates.iter().map(|c| fold(c)).filter(|c| c.len() >= 2) {
        let score = if c == item {
            100
        } else if item.starts_with(&c) || c.starts_with(&item) {
            80
        } else if item.contains(&c) || c.contains(&item) {
            60
        } else {
            let a: HashSet<&str> = item.split(|ch: char| !ch.is_alphanumeric()).filter(|w| w.len() >= 3).collect();
            let shared = c.split(|ch: char| !ch.is_alphanumeric()).filter(|w| w.len() >= 3 && a.contains(w)).count();
            if shared > 0 { 30 + 10 * shared as u32 } else { 0 }
        };
        best = best.max(score);
    }
    best
}

/// System-owned entries (Explorer, the Windows Update flyout host…) are not apps.
fn is_shell_owned(exe_lower: &str) -> bool {
    exe_lower.ends_with("\\explorer.exe") || exe_lower.ends_with("\\monotificationux.exe") || exe_lower.ends_with("\\rundll32.exe")
}

/// Drop bidi / zero-width marks shells put in tooltips (U+202A before "Microsoft 365…").
pub fn clean_name(s: &str) -> String {
    s.lines()
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !matches!(*c as u32, 0x200B..=0x200F | 0x202A..=0x202E | 0x2066..=0x2069 | 0xFEFF))
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn has_area(r: RECT) -> bool {
    r.right - r.left >= 4 && r.bottom - r.top >= 4
}

/// What Quit does once the grace period is over.
#[derive(Debug, PartialEq, Eq)]
pub enum QuitStep {
    Done,
    /// A visible window survived WM_CLOSE: the app is asking the user something.
    LeaveToUser,
    /// Only background processes remain.
    Terminate,
}

pub fn quit_step(alive_processes: usize, visible_windows: usize) -> QuitStep {
    if alive_processes == 0 {
        QuitStep::Done
    } else if visible_windows > 0 {
        QuitStep::LeaveToUser
    } else {
        QuitStep::Terminate
    }
}

/// Exes (lower-case) the live tray tree showed without an icon, with when that was seen.
#[derive(Debug, Default)]
pub struct Absent(Vec<(String, Instant)>);

impl Absent {
    pub fn mark(&mut self, exe: &str, at: Instant) {
        self.clear(exe);
        self.0.push((exe.to_string(), at));
        if self.0.len() > 64 {
            self.0.remove(0);
        }
    }
    pub fn clear(&mut self, exe: &str) {
        self.0.retain(|(e, _)| e != exe);
    }
    pub fn contains(&self, exe: &str, now: Instant, ttl: Duration) -> bool {
        self.0.iter().any(|(e, at)| e == exe && now.saturating_duration_since(*at) < ttl)
    }
}

static ABSENT: Lazy<Mutex<Absent>> = Lazy::new(|| Mutex::new(Absent::default()));

// ---------------------------------------------------------------------------------------------
// Registry + processes
// ---------------------------------------------------------------------------------------------

struct Entry {
    id: String,
    exe: String,
    tooltip: String,
    promoted: bool,
    snapshot: Option<Vec<u8>>,
}

fn reg_value(key: HKEY, sub: &str, name: &str, flags: windows::Win32::System::Registry::REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let wsub = wide(sub);
    let wname = wide(name);
    unsafe {
        let mut size = 0u32;
        let mut kind = REG_VALUE_TYPE::default();
        RegGetValueW(key, PCWSTR(wsub.as_ptr()), PCWSTR(wname.as_ptr()), flags, Some(&mut kind), None, Some(&mut size)).ok().ok()?;
        let mut buf = vec![0u8; size as usize];
        RegGetValueW(
            key,
            PCWSTR(wsub.as_ptr()),
            PCWSTR(wname.as_ptr()),
            flags,
            Some(&mut kind),
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
        .ok()
        .ok()?;
        buf.truncate(size as usize);
        Some(buf)
    }
}

fn reg_string(key: HKEY, sub: &str, name: &str) -> Option<String> {
    let bytes = reg_value(key, sub, name, RRF_RT_REG_SZ)?;
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some(from_wide(&units))
}

fn expand_known_folder(path: &str) -> String {
    let Some((guid, rest)) = split_known_folder(path) else { return path.to_string() };
    unsafe {
        match SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None) {
            Ok(p) => {
                let base = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as *const _));
                Path::new(&base).join(rest).to_string_lossy().into_owned()
            }
            Err(_) => path.to_string(),
        }
    }
}

/// Windows 11's `NotifyIconSettings` when it has entries, else Windows 10's `IconStreams`.
fn read_entries() -> Vec<Entry> {
    let entries = read_notify_settings();
    if !entries.is_empty() {
        return entries;
    }
    let blob = reg_value(HKEY_CURRENT_USER, STREAMS_KEY, "IconStreams", RRF_RT_REG_BINARY).unwrap_or_default();
    parse_icon_streams(&blob)
        .into_iter()
        .map(|(raw, promoted)| {
            let exe = expand_known_folder(&raw);
            Entry { id: format!("is:{}", exe.to_ascii_lowercase()), exe, tooltip: String::new(), promoted, snapshot: None }
        })
        .collect()
}

fn read_notify_settings() -> Vec<Entry> {
    let mut out = Vec::new();
    let wkey = wide(SETTINGS_KEY);
    let mut key = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(wkey.as_ptr()), None, KEY_READ, &mut key) }.is_err() {
        return out;
    }
    let mut index = 0u32;
    loop {
        let mut name = [0u16; 128];
        let mut len = name.len() as u32;
        if unsafe { RegEnumKeyExW(key, index, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) }.is_err() {
            break;
        }
        index += 1;
        let id = from_wide(&name[..len as usize]);
        let Some(raw_exe) = reg_string(key, &id, "ExecutablePath") else { continue };
        let promoted = reg_value(key, &id, "IsPromoted", RRF_RT_REG_DWORD)
            .map(|b| b.first().copied().unwrap_or(0) != 0)
            .unwrap_or(false);
        let snapshot = reg_value(key, &id, "IconSnapshot", RRF_RT_REG_BINARY).filter(|b| b.starts_with(&[0x89, b'P', b'N', b'G']));
        let tooltip = reg_string(key, &id, "InitialTooltip").unwrap_or_default();
        out.push(Entry { id, exe: expand_known_folder(&raw_exe), tooltip, promoted, snapshot });
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
    out
}

/// (pid, lower-cased image path) of every process we can query, or of those with one of these file names (lower case):
/// opening all of them was most of a refresh.
fn processes(named: Option<&HashSet<String>>) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(snap, &mut entry).is_ok();
            while ok {
                let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
                let wanted = named.is_none_or(|n| n.contains(&from_wide(&entry.szExeFile[..len]).to_ascii_lowercase()));
                if let Some(path) = wanted.then(|| apps_enum::process_image_path(entry.th32ProcessID)).flatten() {
                    out.push((entry.th32ProcessID, path.to_ascii_lowercase()));
                }
                ok = Process32NextW(snap, &mut entry).is_ok();
            }
            let _ = CloseHandle(snap);
        }
    }
    out
}

fn file_names<'a>(exes: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
    exes.into_iter().map(|e| e.rsplit('\\').next().unwrap_or(e).to_ascii_lowercase()).collect()
}

fn pids_of(exe_lower: &str) -> Vec<u32> {
    processes(Some(&file_names([exe_lower]))).into_iter().filter(|(_, p)| p == exe_lower).map(|(pid, _)| pid).collect()
}

fn own_exe() -> String {
    std::env::current_exe().map(|p| p.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// Names a tray item may carry for this app, best display name first: a short tooltip, the product
/// name, the file stem. (A tooltip that is a whole sentence is a status, not a name.)
fn candidates_for(exe: &str, tooltip: &str) -> Vec<String> {
    let mut names = Vec::new();
    let tooltip = clean_name(tooltip);
    let friendly = apps_enum::friendly_name(exe);
    if !tooltip.is_empty() && tooltip.chars().count() <= 32 {
        names.push(tooltip.clone());
    }
    names.push(friendly);
    if !tooltip.is_empty() && tooltip.chars().count() > 32 {
        names.push(tooltip);
    }
    if let Some(stem) = Path::new(exe).file_stem().and_then(|s| s.to_str()) {
        names.push(stem.to_string());
    }
    names
}

/// Names seen on real tray items (exe -> tray name), so the list shows them.
static SEEN_NAMES: Lazy<Mutex<Vec<(String, String)>>> = Lazy::new(|| Mutex::new(Vec::new()));

fn remember_name(exe: &str, name: &str) {
    let name = clean_name(name);
    if name.is_empty() {
        return;
    }
    let lower = exe.to_ascii_lowercase();
    let mut seen = SEEN_NAMES.lock();
    seen.retain(|(e, _)| *e != lower);
    seen.push((lower, name));
    if seen.len() > 64 {
        seen.remove(0);
    }
}

/// The entries whose app runs, and those apps' processes.
fn live_entries() -> (Vec<Entry>, Vec<(u32, String)>) {
    let entries = read_entries();
    let procs = processes(Some(&file_names(entries.iter().map(|e| e.exe.as_str()))));
    let running: HashSet<&str> = procs.iter().map(|(_, p)| p.as_str()).collect();
    let mut seen = HashSet::new();
    let live = entries
        .into_iter()
        .filter(|e| {
            let lower = e.exe.to_ascii_lowercase();
            running.contains(lower.as_str()) && !is_shell_owned(&lower) && seen.insert(lower)
        })
        .collect();
    (live, procs)
}

// ---------------------------------------------------------------------------------------------
// Listing
// ---------------------------------------------------------------------------------------------

/// A window icon of one of the app's processes (`hwnd:` keys go through the icon LRU).
fn window_icon_of(pids: &HashSet<u32>) -> Option<String> {
    windows_of(pids)
        .into_iter()
        .filter(|w| w.main_like)
        .find_map(|w| apps_enum::icon_data_url(&format!("hwnd:{}", w.hwnd.0 as isize)))
}

pub fn list() -> Vec<TrayIcon> {
    let (entries, procs) = live_entries();
    // Live UIA names when Windows already exposes the tray (never revealed for this).
    let exposed = overflow_window().is_some() || super::taskbar::explorer_tray().is_some_and(|t| unsafe { IsWindowVisible(t) }.as_bool());
    if exposed {
        if let Ok(Some((names, complete))) = on_uia_thread(exposed_tray_names) {
            reconcile(&entries, &names, complete);
        }
    }
    let pids = |exe_lower: &str| procs.iter().filter(|(_, p)| p == exe_lower).map(|(pid, _)| *pid).collect::<HashSet<u32>>();
    let own = own_exe();
    let seen = SEEN_NAMES.lock().clone();
    let now = Instant::now();
    let mut out = Vec::new();

    for e in entries {
        let lower = e.exe.to_ascii_lowercase();
        if ABSENT.lock().contains(&lower, now, ABSENT_TTL) {
            continue;
        }
        let name = seen
            .iter()
            .find(|(exe, _)| *exe == lower)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| candidates_for(&e.exe, &e.tooltip).into_iter().next().unwrap_or_default());
        let live = super::tray_live::look(&lower);
        let icon_png = live.icon_png
            .or_else(|| apps_enum::icon_data_url(&e.exe))
            .or_else(|| window_icon_of(&pids(&lower)))
            .or_else(|| e.snapshot.as_ref().map(|png| format!("data:image/png;base64,{}", STANDARD.encode(png))));
        let key = if e.exe.is_empty() { String::new() } else { super::app_search::stable_key(&e.exe) };
        out.push(TrayIcon { id: e.id, name: clean_name(&name), is_self: lower == own, can_quit: !super::tray_learn::is_anti_cheat(&e.exe), exe: e.exe, key, icon_png, tip: live.tip, is_hidden_overflow: !e.promoted });
    }
    by_app(out, |i| apps_enum::friendly_name(&i.exe))
}

/// Pure: A to Z by the app's own name, not by what its icon says right now (« Up to date », « 3 unread »), which moved
/// icons around; one list, not Windows' « always shown » icons first (Richard, 2026-12-22: « they seem to not be in any
/// order at all »).
fn by_app(mut icons: Vec<TrayIcon>, app: impl Fn(&TrayIcon) -> String) -> Vec<TrayIcon> {
    icons.sort_by_cached_key(|i| {
        let app = app(i);
        (if app.is_empty() { &i.name } else { &app }.to_lowercase(), i.exe.to_lowercase())
    });
    icons
}

/// Live tray item names. `complete` = the overflow flyout was read too, so an entry missing from
/// `names` really has no icon (otherwise only matches count).
fn reconcile(entries: &[Entry], names: &[String], complete: bool) {
    let now = Instant::now();
    for e in entries {
        let lower = e.exe.to_ascii_lowercase();
        let candidates = candidates_for(&e.exe, &e.tooltip);
        let best = names.iter().map(|n| (match_score(&candidates, n), n)).max_by_key(|(s, _)| *s);
        match best {
            Some((score, name)) if score >= 60 => {
                ABSENT.lock().clear(&lower);
                remember_name(&e.exe, name);
            }
            _ if complete => ABSENT.lock().mark(&lower, now),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------------------------
// UI Automation (read-only unless the item is already exposed)
// ---------------------------------------------------------------------------------------------

struct Item {
    element: IUIAutomationElement,
    name: String,
    rect: RECT,
}

fn bstr(r: windows::core::Result<windows::core::BSTR>) -> String {
    r.map(|b| b.to_string()).unwrap_or_default()
}

/// Notification icons under a shell window (Start, Search, Task View, Widgets, the clock and Quick
/// Settings are other automation ids and never match).
fn tray_items(uia: &IUIAutomation, hwnd: HWND) -> Vec<Item> {
    let mut items = Vec::new();
    unsafe {
        let Ok(root) = uia.ElementFromHandle(hwnd) else { return items };
        let Ok(cond) = uia.CreateTrueCondition() else { return items };
        let Ok(all) = root.FindAll(TreeScope_Descendants, &cond) else { return items };
        for i in 0..all.Length().unwrap_or(0) {
            let Ok(el) = all.GetElement(i) else { continue };
            if bstr(el.CurrentAutomationId()) == "NotifyItemIcon" {
                let rect = el.CurrentBoundingRectangle().unwrap_or_default();
                items.push(Item { name: bstr(el.CurrentName()), element: el, rect });
            }
        }
    }
    items
}

/// The hidden-icons flyout, when the user has it open.
fn overflow_window() -> Option<HWND> {
    let hwnd = unsafe { FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), None) }.ok()?;
    unsafe { IsWindowVisible(hwnd) }.as_bool().then_some(hwnd)
}

/// Tray items Windows currently exposes, plus whether the overflow was among them.
fn exposed_items(uia: &IUIAutomation) -> Option<(Vec<Item>, bool)> {
    let tray = super::taskbar::explorer_tray()?;
    let mut items: Vec<Item> = if unsafe { IsWindowVisible(tray) }.as_bool() { tray_items(uia, tray) } else { Vec::new() };
    let overflow = overflow_window();
    if let Some(o) = overflow {
        items.extend(tray_items(uia, o));
    }
    items.retain(|i| has_area(i.rect));
    (!items.is_empty()).then_some((items, overflow.is_some()))
}

fn exposed_tray_names() -> Result<Option<(Vec<String>, bool)>, String> {
    let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.map_err(|e| e.to_string())?;
    Ok(exposed_items(&uia).map(|(items, complete)| (items.into_iter().map(|i| i.name).collect(), complete)))
}

/// Invoke the item if (and only if) Windows already exposes it: no cursor, no reveal.
fn silent_invoke(candidates: &[String]) -> Result<bool, String> {
    let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.map_err(|e| e.to_string())?;
    let Some((items, _)) = exposed_items(&uia) else { return Ok(false) };
    let Some(item) = items.into_iter().map(|i| (match_score(candidates, &i.name), i)).filter(|(s, _)| *s >= 60).max_by_key(|(s, _)| *s).map(|(_, i)| i)
    else {
        return Ok(false);
    };
    unsafe {
        if let Ok(invoke) = item.element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) {
            if invoke.Invoke().is_ok() {
                return Ok(true);
            }
        }
        if let Ok(legacy) = item.element.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId) {
            if legacy.DoDefaultAction().is_ok() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Run `f` on a fresh COM-MTA thread (UIA objects never leave it).
fn on_uia_thread<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    std::thread::Builder::new()
        .name("lucent-tray-uia".into())
        .spawn(move || {
            let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let out = f();
            if init.is_ok() {
                unsafe { CoUninitialize() };
            }
            out
        })
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "the tray worker crashed".to_string())?
}

// ---------------------------------------------------------------------------------------------
// Application windows
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ProcWindow {
    hwnd: HWND,
    visible: bool,
    iconic: bool,
    /// Not owned by a visible window, not a tool window, titled: what a user calls "the app's
    /// window" (a hidden owner is the classic trick to keep a window off the taskbar).
    main_like: bool,
    area: i64,
}

/// Top-level windows (visible or not) of these processes. Never includes shell windows: the pids
/// come from the app's executable, and shell executables are never listed.
fn windows_of(pids: &HashSet<u32>) -> Vec<ProcWindow> {
    struct Ctx<'a> {
        pids: &'a HashSet<u32>,
        out: Vec<ProcWindow>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        let pid = apps_enum::window_pid(hwnd);
        if ctx.pids.contains(&pid) {
            unsafe {
                let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid() && IsWindowVisible(o).as_bool());
                let mut r = RECT::default();
                let _ = GetWindowRect(hwnd, &mut r);
                ctx.out.push(ProcWindow {
                    hwnd,
                    visible: IsWindowVisible(hwnd).as_bool(),
                    iconic: IsIconic(hwnd).as_bool(),
                    main_like: !owned && ex & WS_EX_TOOLWINDOW.0 == 0 && GetWindowTextLengthW(hwnd) > 0,
                    area: i64::from(r.right - r.left) * i64::from(r.bottom - r.top),
                });
            }
        }
        BOOL(1)
    }
    let mut ctx = Ctx { pids, out: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

fn bring_to_front(w: &ProcWindow) {
    unsafe {
        if !w.visible {
            let _ = ShowWindow(w.hwnd, SW_SHOW);
        }
        if w.iconic || !w.visible {
            let _ = ShowWindow(w.hwnd, SW_RESTORE);
        }
    }
    apps_enum::focus(w.hwnd);
}

/// The largest main-like window, visible ones only or hidden ones only.
fn main_window(windows: &[ProcWindow], visible: bool) -> Option<ProcWindow> {
    windows
        .iter()
        .filter(|w| w.main_like && w.visible == visible)
        .filter(|w| visible || w.area >= 200 * 120)
        // A hidden window must look like a real frame (not a 0x0 message sink).
        .filter(|w| visible || unsafe { GetWindowLongW(w.hwnd, GWL_STYLE) as u32 } & WS_CAPTION.0 != 0)
        .max_by_key(|w| (!w.iconic, w.area))
        .cloned()
}

/// Tray frameworks whose hidden icon host window has a fixed, public callback message, so Herzbar can post the
/// same left click the shell would, without the shell (its icon table lives in Explorer's memory, never read).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayHost {
    /// .NET `NotifyIcon` (G-Helper, many vendor utilities): legacy callback `WM_USER + 1024`, lParam = mouse message.
    WinForms,
    /// Hardcodet `TaskbarIcon` (WPF apps): `WM_USER`, lParam = mouse message (icon id 0 in the high word).
    Wpf,
    /// Qt `QSystemTrayIcon`: `WM_APP + 101`, NOTIFYICON_VERSION_4 (lParam = NIN_SELECT | id << 16, wParam = x, y).
    Qt,
    /// Electron `Tray` (O+Connect and other Electron apps): `WM_APP + 1`, wParam = icon id, lParam = mouse message; the
    /// click fires on the button down.
    Electron,
    /// PowerToys Awake's own Shell_NotifyIcon window (Awake/Core/TrayHelper.cs): `WM_USER`, wParam = icon id 1000,
    /// lParam = mouse message; either button down opens its menu.
    Awake,
    /// PowerToys' own icon (src/runner/tray_icon.cpp): `WM_APP`, lParam = mouse message, menu on the right button up.
    PowerToys,
    /// tailscale/walk (Go: Tailscale): the first message its icon class allocates, `WM_USER + 3`, NOTIFYICON_VERSION_4. An
    /// icon registered by GUID has a window of its own, the others share one; a window without the icon ignores it.
    Walk,
    /// The tray-icon crate (Tauri apps): message 6002, lParam = mouse message, menu on the right button up.
    Tauri,
    /// espanso (espanso-ui/src/win32/native.cpp): `WM_APP + 1`, lParam = mouse message, menu on either button up.
    Espanso,
}

/// The host a hidden, untitled top-level window stands for, from its class name.
pub fn tray_host(class: &str) -> Option<TrayHost> {
    // `.0.` = class style 0, the bare NativeWindow NotifyIcon uses; forms and controls register CS_DBLCLKS (`.8.`, `.b.`).
    if class.starts_with("WindowsForms10.Window.0.app.") {
        Some(TrayHost::WinForms)
    } else if class.starts_with("WPFTaskbarIcon_") {
        Some(TrayHost::Wpf)
    } else if class == "QTrayIconMessageWindowClass" || (class.starts_with("Qt") && class.ends_with("TrayIconMessageWindowClass")) {
        // Qt 5.10 and later put their version in front: Qt51513TrayIconMessageWindowClass (PixPin).
        Some(TrayHost::Qt)
    } else if class == "Electron_NotifyIconHostWindow" || class == "Chrome_StatusTrayWindow" {
        Some(TrayHost::Electron)
    } else if class == "Awake.MessageWindow" {
        Some(TrayHost::Awake)
    } else if class == "PToyTrayIconWindow" {
        Some(TrayHost::PowerToys)
    } else if class == "WalkNotifyIconSink" {
        Some(TrayHost::Walk)
    } else if class == "tray_icon_app" {
        Some(TrayHost::Tauri)
    } else if class == "EspansoUI" {
        Some(TrayHost::Espanso)
    } else {
        None
    }
}

/// Messages (msg, wParam, lParam) of one left click on that host's icon, cursor at `x`, `y`.
pub fn tray_click_messages(host: TrayHost, x: i32, y: i32) -> Vec<(u32, usize, isize)> {
    const NIN_SELECT: u32 = WM_USER;
    let (down, up) = (WM_LBUTTONDOWN as isize, WM_LBUTTONUP as isize);
    match host {
        TrayHost::WinForms => vec![(WM_USER + 1024, 0, down), (WM_USER + 1024, 0, up)],
        TrayHost::Wpf => vec![(WM_USER, 0, down), (WM_USER, 0, up)],
        // Version 4 reports a left click as NIN_SELECT only (Qt ignores the raw button messages there).
        TrayHost::Qt => vec![(WM_APP + 101, ((y as u16 as usize) << 16) | x as u16 as usize, NIN_SELECT as isize)],
        // shortcut: 3 = the first Tray an Electron app creates (ids start at 2 + 1); an app that rebuilt its icon has a
        // later id, the click is then ignored and open_target falls through to relaunching the exe.
        TrayHost::Electron => vec![(WM_APP + 1, 3, down)],
        // Awake has no window: a left click opens the same menu, as in the Windows tray.
        TrayHost::Awake => vec![(WM_USER, 1000, down)],
        TrayHost::PowerToys => vec![(WM_APP, 0, down), (WM_APP, 0, up)],
        TrayHost::Walk => vec![(WM_USER + 3, ((y as u16 as usize) << 16) | x as u16 as usize, NIN_SELECT as isize)],
        TrayHost::Tauri => vec![(TAURI_TRAY, 0, down), (TAURI_TRAY, 0, up)],
        TrayHost::Espanso => vec![(WM_APP + 1, 0, up)],
    }
}

/// `WM_USER_TRAYICON` of the tray-icon crate.
const TAURI_TRAY: u32 = 6002;

/// Messages of one right click on that host's icon: the app opens its own context menu at the cursor.
pub fn tray_menu_messages(host: TrayHost, x: i32, y: i32) -> Vec<(u32, usize, isize)> {
    let (down, up) = (WM_RBUTTONDOWN as isize, WM_RBUTTONUP as isize);
    match host {
        // NotifyIcon shows its ContextMenuStrip on the button up.
        TrayHost::WinForms => vec![(WM_USER + 1024, 0, down), (WM_USER + 1024, 0, up)],
        // Hardcodet's default PopupActivation opens the ContextMenu on the right button up.
        TrayHost::Wpf => vec![(WM_USER, 0, down), (WM_USER, 0, up)],
        // Version 4 reports a right click as WM_CONTEXTMENU, anchor in wParam.
        TrayHost::Qt => vec![(WM_APP + 101, ((y as u16 as usize) << 16) | x as u16 as usize, WM_CONTEXTMENU as isize)],
        // Chromium's host (Electron, and Chromium browsers such as Vivaldi) treats the right button down as the context
        // click, for the icon whose id is in wParam. Ids are 2 + a counter, so an app that made more than one icon, or
        // rebuilt it, is not at 3 (Copilot: 9): post to ids 1..=16, the host ignores ids it does not have.
        TrayHost::Electron => (1..=16).map(|id| (WM_APP + 1, id, down)).collect(),
        TrayHost::Awake => vec![(WM_USER, 1000, down)],
        TrayHost::PowerToys => vec![(WM_APP, 0, up)],
        TrayHost::Walk => vec![(WM_USER + 3, ((y as u16 as usize) << 16) | x as u16 as usize, WM_CONTEXTMENU as isize)],
        TrayHost::Tauri => vec![(TAURI_TRAY, 0, down), (TAURI_TRAY, 0, up)],
        TrayHost::Espanso => vec![(WM_APP + 1, 0, up)],
    }
}

/// Which host to click when an app owns several: a precise framework window wins over the WinForms class, which
/// also names any bare NativeWindow (O+Connect, an Electron app, carries one from a .NET component).
fn host_rank(host: TrayHost) -> u8 {
    match host {
        TrayHost::WinForms => 0,
        _ => 1,
    }
}

/// Post a left click to the app's tray icon host, as the shell would: `AllowSetForegroundWindow` first so the app may
/// raise its window, `PostMessageW` only (a hung app never blocks Herzbar). False when no known host exists or Windows
/// refused the post (an elevated app: UIPI), and when nothing of the app showed within `CLICK_ANSWER` (wrong host
/// guessed, or an app that opens on double-click only): the caller then tries its next way.
fn post_tray_click(pids: &HashSet<u32>, menu: bool) -> Option<Vec<isize>> {
    struct Ctx<'a> {
        pids: &'a HashSet<u32>,
        found: Option<(HWND, u32, TrayHost)>,
        /// Every window of a `Walk` app: which one holds the icon cannot be told from outside.
        walk: Vec<HWND>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        let pid = apps_enum::window_pid(hwnd);
        if ctx.pids.contains(&pid) && unsafe { !IsWindowVisible(hwnd).as_bool() } {
            let mut buf = [0u16; 128];
            let len = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
            // NotifyIcon's window has no title; other untitled-class WinForms windows (timers…) carry one.
            let host = tray_host(&from_wide(&buf[..len])).filter(|h| *h != TrayHost::WinForms || unsafe { GetWindowTextLengthW(hwnd) } == 0);
            if host == Some(TrayHost::Walk) {
                ctx.walk.push(hwnd);
            }
            if let Some(host) = host.filter(|h| ctx.found.is_none_or(|(_, _, f)| host_rank(*h) > host_rank(f))) {
                ctx.found = Some((hwnd, pid, host));
            }
        }
        BOOL(1)
    }
    let mut ctx = Ctx { pids, found: None, walk: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    let Some((hwnd, _, host)) = ctx.found else { return None };
    let mut cursor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cursor);
    }
    let messages = if menu { tray_menu_messages(host, cursor.x, cursor.y) } else { tray_click_messages(host, cursor.x, cursor.y) };
    let to = if host == TrayHost::Walk { ctx.walk } else { vec![hwnd] };
    deliver(pids, hwnd, &to, &messages, menu, CLICK_ANSWER)
}

const CLICK_ANSWER: Duration = Duration::from_millis(900);

/// Post `messages` to the windows `to` and wait for the app to show something: its new windows, None when nothing came.
fn deliver(pids: &HashSet<u32>, hwnd: HWND, to: &[HWND], messages: &[(u32, usize, isize)], menu: bool, max: Duration) -> Option<Vec<isize>> {
    let shown_before: HashSet<isize> = windows_of(pids).iter().filter(|w| w.visible).map(|w| w.hwnd.0 as isize).collect();
    let fg_before = unsafe { GetForegroundWindow() };
    unsafe {
        let _ = AllowSetForegroundWindow(apps_enum::window_pid(hwnd));
        // A menu needs its app in front or it opens behind / closes at once: hand the foreground over
        // while the dock still holds it from the click (apps do the same before TrackPopupMenu).
        if menu {
            let _ = SetForegroundWindow(hwnd);
        }
    }
    let posted = to
        .iter()
        .all(|&hwnd| messages.iter().all(|&(msg, w, l)| unsafe { PostMessageW(Some(hwnd), msg, WPARAM(w), LPARAM(l)) }.is_ok()));
    if !posted {
        return None;
    }
    // PostMessage succeeds whether or not the app reacts: wait for a window (panel, menu) of the app to appear.
    let start = Instant::now();
    while start.elapsed() < max {
        std::thread::sleep(Duration::from_millis(50));
        let fg = unsafe { GetForegroundWindow() };
        let fresh: Vec<isize> = windows_of(pids).iter().filter(|w| w.visible && !shown_before.contains(&(w.hwnd.0 as isize))).map(|w| w.hwnd.0 as isize).collect();
        if !fresh.is_empty() {
            return Some(fresh);
        }
        if fg != fg_before && fg != hwnd && pids.contains(&apps_enum::window_pid(fg)) {
            return Some(vec![fg.0 as isize]);
        }
    }
    None
}

/// Wait (at most `max`) until every window in `shown` is hidden or gone: the app's menu was dismissed.
pub fn wait_closed(shown: &[isize], max: Duration) {
    let start = Instant::now();
    while start.elapsed() < max {
        let open = shown.iter().any(|&h| unsafe { IsWindowVisible(HWND(h as *mut _)).as_bool() });
        if !open {
            return;
        }
        // The expanded tray card is a topmost Herzbar window that is re-raised when it updates, so a
        // menu opened from it can land behind it. Keep the menu on top while it is open.
        raise_menus(shown);
        std::thread::sleep(Duration::from_millis(120));
    }
}

/// Bring the app's menu windows to the top of the topmost band, above Herzbar's own windows. Only
/// windows that are already topmost (menus are: class #32768, and Qt / Electron popup menus) are
/// touched: a normal window is never made topmost by this.
fn raise_menus(shown: &[isize]) {
    for &h in shown {
        let hwnd = HWND(h as *mut _);
        unsafe {
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOPMOST.0 != 0 && IsWindowVisible(hwnd).as_bool() {
                crate::win32::dwm_guard::trace("tray menu topmost", hwnd.0 as isize);
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
}

/// The right click on an app whose icon was learned (`tray_learn`); `max`: how long its menu may take.
fn learned_menu(key: &str, pids: &HashSet<u32>, hwnd: HWND, mut learned: super::tray_learn::Learned, max: Duration) -> Option<Vec<isize>> {
    let mut cursor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cursor);
    }
    let shown = super::tray_learn::versions(&learned).into_iter().find_map(|v| deliver(pids, hwnd, &[hwnd], &super::tray_learn::right_click(&learned, v, cursor.x, cursor.y), true, max).map(|shown| (v, shown)));
    let (version, windows) = shown?;
    learned.version = Some(version);
    super::tray_learn::remember(key, hwnd, learned);
    Some(windows)
}

/// Open the app's own tray menu; Ok(the menu's windows) to wait on, Err("menu-unavailable") when the app
/// neither has a known tray host nor could be learned, or did not answer (the dock shows Herzbar's menu instead).
pub fn open_menu(id: &str) -> Result<Vec<isize>, String> {
    let target = target_by_id(id)?;
    if target.pids.is_empty() {
        return Err("this app is no longer running".into());
    }
    if super::tray_learn::is_anti_cheat(&target.exe) {
        // Nothing is posted to it: Herzbar's own menu, always.
        crate::win32::exit_log(&format!("tray menu: {} left alone: anti-cheat", target.exe));
        return Err("menu-unavailable".into());
    }
    let key = super::app_search::stable_key(&target.exe);
    let shown = super::tray_learn::known(&key, &target.pids)
        .and_then(|(hwnd, learned)| learned_menu(&key, &target.pids, hwnd, learned, CLICK_ANSWER))
        .or_else(|| post_tray_click(&target.pids, true))
        .or_else(|| match super::tray_learn::learn(&target.pids) {
            Ok((hwnd, learned)) => {
                crate::win32::exit_log(&format!("tray menu: {} learned {learned:?}", target.exe));
                // Kept even when no menu comes in time: the app is asked only once per run, and a first menu can be slow.
                super::tray_learn::keep(&key, hwnd, learned.clone());
                learned_menu(&key, &target.pids, hwnd, learned, CLICK_ANSWER * 2)
            }
            Err(why) => {
                crate::win32::exit_log(&format!("tray menu: {} not learned: {why}", target.exe));
                None
            }
        });
    if shown.is_none() {
        // No known tray host answered: record the app's hidden window classes (names only) so a host can be added.
        let mut classes: Vec<String> = windows_of(&target.pids)
            .iter()
            .filter(|w| !w.visible)
            .map(|w| {
                let mut buf = [0u16; 128];
                let len = unsafe { GetClassNameW(w.hwnd, &mut buf) }.max(0) as usize;
                from_wide(&buf[..len])
            })
            .collect();
        classes.sort();
        classes.dedup();
        classes.truncate(24);
        crate::win32::exit_log(&format!("tray menu: {} hidden classes: {}", target.exe, classes.join(", ")));
    }
    if let Some(windows) = &shown {
        raise_menus(windows);
    }
    crate::win32::exit_log(&format!("tray menu: {} answered={}", target.exe, shown.as_ref().map_or(0, Vec::len)));
    shown.ok_or_else(|| "menu-unavailable".into())
}

/// What an action needs to know about its target app.
struct Target {
    exe: String,
    pids: HashSet<u32>,
    candidates: Vec<String>,
}

fn open_target(t: &Target) -> Result<Outcome, String> {
    if t.pids.is_empty() {
        return Err("this app is no longer running".into());
    }
    let windows = windows_of(&t.pids);
    if let Some(w) = main_window(&windows, true) {
        bring_to_front(&w);
        return Ok(Outcome::Focused);
    }
    let candidates = t.candidates.clone();
    if on_uia_thread(move || silent_invoke(&candidates)).unwrap_or(false) {
        return Ok(Outcome::Invoked);
    }
    // The click the user meant: the app's own tray handler opens whatever it opens (G-Helper's panel).
    if !super::tray_learn::is_anti_cheat(&t.exe) && post_tray_click(&t.pids, false).is_some() {
        return Ok(Outcome::Invoked);
    }
    // Packaged apps (WindowsApps) cannot be started from their image path.
    let packaged = t.exe.to_ascii_lowercase().contains("\\windowsapps\\");
    if !packaged && Path::new(&t.exe).is_file() && apps_enum::shell_open(&t.exe, None).is_ok() {
        return Ok(Outcome::Launched);
    }
    if let Some(w) = main_window(&windows, false) {
        bring_to_front(&w);
        return Ok(Outcome::Shown);
    }
    Err("this app has no window to open".into())
}

fn is_alive(pid: u32) -> bool {
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(h) => {
                let alive = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
                let _ = CloseHandle(h);
                alive
            }
            Err(_) => false,
        }
    }
}

fn quit_target(t: &Target) -> Result<Outcome, String> {
    let own = std::process::id();
    let pids: HashSet<u32> = t.pids.iter().copied().filter(|p| *p != own).collect();
    if pids.is_empty() {
        return Err("this app is no longer running".into());
    }
    for w in windows_of(&pids) {
        unsafe {
            let _ = PostMessageW(Some(w.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    let start = Instant::now();
    let mut alive: HashSet<u32> = pids.clone();
    while start.elapsed() < QUIT_GRACE {
        alive.retain(|p| is_alive(*p));
        if alive.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let visible = windows_of(&alive).iter().filter(|w| w.visible && w.main_like).count();
    match quit_step(alive.len(), visible) {
        QuitStep::Done => Ok(Outcome::Closed),
        QuitStep::LeaveToUser => Ok(Outcome::StillOpen),
        QuitStep::Terminate => {
            let mut denied = 0;
            for pid in &alive {
                unsafe {
                    match OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, false, *pid) {
                        Ok(h) => {
                            if TerminateProcess(h, 0).is_err() {
                                denied += 1;
                            }
                            let _ = CloseHandle(h);
                        }
                        Err(_) => denied += 1,
                    }
                }
            }
            if denied > 0 && denied == alive.len() {
                Err("Windows refused to close this app (it may run as administrator)".into())
            } else {
                Ok(Outcome::Terminated)
            }
        }
    }
}

fn target_by_id(id: &str) -> Result<Target, String> {
    let e = live_entries().0.into_iter().find(|e| e.id == id).ok_or_else(|| "this tray app is no longer running".to_string())?;
    let lower = e.exe.to_ascii_lowercase();
    Ok(Target { pids: pids_of(&lower).into_iter().collect(), candidates: candidates_for(&e.exe, &e.tooltip), exe: e.exe })
}

/// Open / Settings / Quit for a tray app. lucent's own entry is refused (the dock opens its
/// Settings modal or runs the restore-and-quit path itself).
pub fn act(id: &str, action: Action) -> Result<Outcome, String> {
    let target = target_by_id(id)?;
    if target.exe.to_ascii_lowercase() == own_exe() || target.pids.contains(&std::process::id()) {
        return Err("lucent's own entry is handled by the dock".into());
    }
    match action {
        Action::Open | Action::Settings => open_target(&target),
        // No known tray host (or the app ignored the click): the dock shows Herzbar's own menu instead.
        Action::Menu => {
            if target.pids.is_empty() {
                return Err("this app is no longer running".into());
            }
            open_menu(id).map(|_| Outcome::Invoked)
        }
        Action::Quit if super::tray_learn::is_anti_cheat(&target.exe) => Err("Herzbar does not close anti-cheat programs".into()),
        Action::Quit => {
            let out = quit_target(&target);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    #[test]
    fn the_card_is_a_to_z_by_app_not_by_status_or_windows_setting() {
        let icon = |exe: &str, name: &str, hidden: bool| TrayIcon { id: exe.into(), name: name.into(), is_self: false, exe: exe.into(), key: String::new(), icon_png: None, tip: None, is_hidden_overflow: hidden, can_quit: true };
        let app = |i: &TrayIcon| match i.exe.as_str() {
            "od" => "Microsoft OneDrive".to_string(),
            "dc" => "discord".to_string(),
            "st" => "Steam".to_string(),
            _ => String::new(),
        };
        let order = |v: Vec<TrayIcon>| by_app(v, app).into_iter().map(|i| i.exe).collect::<Vec<_>>();
        let all = vec![icon("st", "Steam", false), icon("od", "Up to date", true), icon("", "Backup", true), icon("dc", "3 unread", true)];
        assert_eq!(order(all), ["", "dc", "od", "st"]);
        // Another status text: the same order.
        assert_eq!(order(vec![icon("od", "Syncing 4 files", true), icon("dc", "Zzz", false)]), ["dc", "od"]);
    }

    #[test]
    fn known_folder_prefixes_are_split() {
        let (guid, rest) = split_known_folder(r"{6D809377-6AF0-444B-8957-A3773F02200E}\AMD\CNext\RadeonSoftware.exe").unwrap();
        assert_eq!(guid, GUID::from_u128(0x6D809377_6AF0_444B_8957_A3773F02200E));
        assert_eq!(rest, r"AMD\CNext\RadeonSoftware.exe");
        assert!(split_known_folder(r"C:\Riot Games\Riot Client\RiotClientServices.exe").is_none());
        assert!(split_known_folder(r"{nope}\x.exe").is_none());
        let expanded = expand_known_folder(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Riot Vanguard\vgtray.exe");
        assert!(expanded.to_ascii_lowercase().ends_with(r"program files\riot vanguard\vgtray.exe"), "{expanded}");
    }

    #[test]
    fn tray_clicks_match_each_framework_callback() {
        assert_eq!(tray_host("WindowsForms10.Window.0.app.0.141b42a_r6_ad1"), Some(TrayHost::WinForms));
        assert_eq!(tray_host("WindowsForms10.Window.8.app.0.141b42a_r6_ad1"), None, "a form, not the NotifyIcon window");
        assert_eq!(tray_host("WPFTaskbarIcon_6f2d0c1e-0000-0000-0000-000000000000"), Some(TrayHost::Wpf));
        assert_eq!(tray_host("QTrayIconMessageWindowClass"), Some(TrayHost::Qt));
        assert_eq!(tray_host("Electron_NotifyIconHostWindow"), Some(TrayHost::Electron));
        assert_eq!(tray_menu_messages(TrayHost::WinForms, 0, 0), [(WM_USER + 1024, 0, WM_RBUTTONDOWN as isize), (WM_USER + 1024, 0, WM_RBUTTONUP as isize)]);
        assert_eq!(tray_menu_messages(TrayHost::Qt, 10, 20), [(WM_APP + 101, (20 << 16) | 10, WM_CONTEXTMENU as isize)]);
        assert!(host_rank(TrayHost::Electron) > host_rank(TrayHost::WinForms));
        assert_eq!(tray_host("Chrome_WidgetWin_1"), None);
        // WinForms: legacy callback, button down then up (MouseClick fires on the up).
        assert_eq!(tray_click_messages(TrayHost::WinForms, 10, 20), vec![(0x800, 0, 0x201), (0x800, 0, 0x202)]);
        assert_eq!(tray_click_messages(TrayHost::Wpf, 10, 20), vec![(0x400, 0, 0x201), (0x400, 0, 0x202)]);
        // Version 4: NIN_SELECT with icon id 0 in the high word, the cursor in wParam (negative x on a left screen).
        assert_eq!(tray_click_messages(TrayHost::Qt, -5, 20), vec![(0x8065, (20 << 16) | 0xFFFB, 0x400)]);
        assert_eq!(tray_click_messages(TrayHost::Electron, 10, 20), vec![(0x8001, 3, 0x201)]);
        // Chromium browsers (Vivaldi, Chrome, Edge) host their tray icon in the same StatusTray code as Electron.
        assert_eq!(tray_host("Chrome_StatusTrayWindow"), Some(TrayHost::Electron));
        // The right click goes to every plausible icon id: only the icon that exists reacts, so an app that
        // numbered its icon differently (Vivaldi) still opens its menu.
        let menu = tray_menu_messages(TrayHost::Electron, 0, 0);
        assert_eq!(menu.len(), 16);
        // PowerToys Awake (hidden classes logged on 2.1.5-15: .NET-BroadcastEventWindow, Awake.MessageWindow, IME).
        assert_eq!(tray_host("Awake.MessageWindow"), Some(TrayHost::Awake));
        // Classes logged on the XPS on 2026-12-22, where every right click fell back to Herzbar's menu; the messages are
        // from each project's source.
        assert_eq!(tray_host("Qt51513TrayIconMessageWindowClass"), Some(TrayHost::Qt));
        assert_eq!(tray_host("Qt51513QWindowToolSaveBits"), None);
        assert_eq!(tray_host("PToyTrayIconWindow"), Some(TrayHost::PowerToys));
        assert_eq!(tray_menu_messages(TrayHost::PowerToys, 0, 0), [(0x8000, 0, 0x205)]);
        assert_eq!(tray_host("WalkNotifyIconSink"), Some(TrayHost::Walk));
        assert_eq!(tray_menu_messages(TrayHost::Walk, 10, 20), [(0x403, (20 << 16) | 10, 0x7b)]);
        assert_eq!(tray_menu_messages(TrayHost::Tauri, 0, 0).last(), Some(&(6002, 0, 0x205)));
        assert_eq!(tray_menu_messages(TrayHost::Espanso, 0, 0), [(0x8001, 0, 0x205)]);
        assert_eq!(tray_host(".NET-BroadcastEventWindow.3b3f729.0"), None);
        assert_eq!(tray_menu_messages(TrayHost::Awake, 0, 0), [(0x400, 1000, 0x204)]);
        assert!(menu.iter().all(|&(m, _, l)| m == WM_APP + 1 && l == WM_RBUTTONDOWN as isize));
        assert_eq!(menu.iter().map(|&(_, w, _)| w).collect::<Vec<_>>(), (1..=16).collect::<Vec<usize>>());
    }

    #[test]
    fn tray_item_names_match_registry_entries() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(match_score(&names(&["Riot Client"]), "Riot Client"), 100);
        assert_eq!(match_score(&names(&["Discord", "Discord"]), " Discord"), 100);
        assert!(match_score(&names(&["AMD Software", "RadeonSoftware"]), "AMD Software: Adrenalin Edition\nMise à jour disponible") >= 80);
        assert!(match_score(&names(&["Vanguard tray notification.", "vgtray"]), "Riot Vanguard") > 0);
        assert_eq!(match_score(&names(&["Discord"]), "Riot Client"), 0);
        assert_eq!(match_score(&names(&["Discord"]), ""), 0);
    }

    /// One `IconStreams` record: ROT13 path, then the visibility DWORD; the rest stays zero.
    fn stream_record(path: &str, visibility: u32) -> Vec<u8> {
        let mut record = vec![0u8; STREAM_RECORD];
        for (i, unit) in path.encode_utf16().map(rot13).enumerate() {
            record[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
        }
        record[STREAM_PATH..STREAM_PATH + 4].copy_from_slice(&visibility.to_le_bytes());
        record
    }

    #[test]
    fn icon_streams_records_decode() {
        assert_eq!(rot13(u16::from(b'D')), u16::from(b'Q'));
        assert_eq!(rot13(rot13(u16::from(b'x'))), u16::from(b'x'));
        let mut blob = vec![0u8; STREAM_HEADER];
        blob.extend(stream_record(r"C:\Users\me\AppData\Local\Discord\app-1.0\Discord.exe", 2));
        blob.extend(stream_record(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Riot Vanguard\vgtray.exe", 0));
        blob.extend(stream_record("not a path", 2));
        assert_eq!(
            parse_icon_streams(&blob),
            vec![
                (r"C:\Users\me\AppData\Local\Discord\app-1.0\Discord.exe".to_string(), true),
                (r"{6D809377-6AF0-444B-8957-A3773F02200E}\Riot Vanguard\vgtray.exe".to_string(), false),
            ]
        );
        // Another layout (a truncated or newer blob) is ignored, never misread.
        assert!(parse_icon_streams(&blob[..blob.len() - 1]).is_empty());
        assert!(parse_icon_streams(&[]).is_empty());
    }

    #[test]
    fn tooltip_names_are_cleaned() {
        assert_eq!(clean_name("\u{202a}Microsoft 365 \u{202c}\nline two"), "Microsoft 365");
        assert_eq!(clean_name(" Discord "), "Discord");
    }

    #[test]
    fn apps_without_a_live_icon_are_hidden_for_a_while() {
        let mut absent = Absent::default();
        let t0 = Instant::now();
        let ttl = Duration::from_secs(600);
        absent.mark(r"c:\epic\launcher.exe", t0);
        assert!(absent.contains(r"c:\epic\launcher.exe", t0 + Duration::from_secs(5), ttl));
        assert!(!absent.contains(r"c:\epic\launcher.exe", t0 + Duration::from_secs(601), ttl));
        absent.clear(r"c:\epic\launcher.exe");
        assert!(!absent.contains(r"c:\epic\launcher.exe", t0, ttl));
        for i in 0..100 {
            absent.mark(&format!("c:\\x{i}.exe"), t0);
        }
        assert_eq!(absent.0.len(), 64);
    }

    #[test]
    fn quit_terminates_only_background_leftovers() {
        assert_eq!(quit_step(0, 0), QuitStep::Done);
        // A "save changes?" prompt survived WM_CLOSE: never kill the app under the user's eyes.
        assert_eq!(quit_step(1, 1), QuitStep::LeaveToUser);
        assert_eq!(quit_step(3, 0), QuitStep::Terminate);
        assert_eq!(Action::parse("quit"), Some(Action::Quit));
        assert_eq!(Action::parse("open"), Some(Action::Open));
        assert!(Action::parse("right").is_none());
    }

    #[test]
    fn shell_entries_are_not_apps() {
        assert!(is_shell_owned(r"c:\windows\explorer.exe"));
        assert!(!is_shell_owned(r"c:\users\me\appdata\local\discord\app-1.0\discord.exe"));
    }

    /// (Shell_TrayWnd visible, overflow flyout open, Win10 overflow visible, cursor).
    fn shell_state() -> (bool, bool, bool, (i32, i32)) {
        unsafe {
            let tray = FindWindowW(w!("Shell_TrayWnd"), None).is_ok_and(|h| IsWindowVisible(h).as_bool());
            let legacy = FindWindowW(w!("NotifyIconOverflowWindow"), None).is_ok_and(|h| IsWindowVisible(h).as_bool());
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            (tray, overflow_window().is_some(), legacy, (p.x, p.y))
        }
    }

    /// Real enumeration on this machine: silent (the shell UI and cursor are untouched), every
    /// entry is a running non-shell app with a unique id, and a running lucent is listed.
    #[test]
    fn real_tray_enumeration_is_silent_and_includes_lucent() {
        let before = shell_state();
        // Running before or after the listing: an app that exits mid-list (a call ending) is not a failure (build 114).
        let procs_before: HashSet<String> = processes(None).into_iter().map(|(_, p)| p).collect();
        let icons = list();
        let after = shell_state();
        for t in &icons {
            eprintln!("tray: {} | overflow={} | self={} | icon={} | {}", t.name, t.is_hidden_overflow, t.is_self, t.icon_png.is_some(), t.exe);
        }
        // Listing must never reveal the tray or open an overflow. (The user may open the native
        // flyout or move the mouse meanwhile: only transitions listing could cause are checked.)
        assert_eq!(before.0, after.0, "Shell_TrayWnd visibility changed while listing");
        assert!(before.1 || !after.1, "listing opened the hidden-icons flyout");
        assert!(before.2 || !after.2, "listing opened the legacy overflow window");
        let mut procs: HashSet<String> = processes(None).into_iter().map(|(_, p)| p).collect();
        procs.extend(procs_before);
        let mut ids = HashSet::new();
        for t in &icons {
            assert!(ids.insert(t.id.clone()), "duplicate id {}", t.id);
            assert!(procs.contains(&t.exe.to_ascii_lowercase()), "{} is not running", t.exe);
            assert!(!is_shell_owned(&t.exe.to_ascii_lowercase()));
            assert!(!t.name.is_empty(), "{}", t.exe);
        }
        // The dev / release binary is lucent.exe, the bundled app Herzbar.exe.
        let is_app = |p: &str| p.ends_with("\\lucent.exe") || p.ends_with("\\lucent.exe");
        if procs.iter().any(|p| is_app(p)) {
            assert!(icons.iter().any(|t| is_app(&t.exe.to_ascii_lowercase())), "a running Herzbar must list itself");
        }
        assert!(act("no-such-id", Action::Open).is_err());
    }

    /// Open + Quit on a real throw-away window (a PowerShell WinForms form): the window is focused
    /// and then closed by WM_CLOSE, and neither Shell_TrayWnd nor any overflow window is shown,
    /// nor the cursor moved. Takes focus briefly: `cargo test --lib tray_icons -- --ignored`.
    #[test]
    #[ignore]
    fn open_and_quit_act_on_the_app_never_on_the_shell() {
        let title = format!("lucent-tray-test-{}", std::process::id());
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; $f = New-Object System.Windows.Forms.Form; $f.Text = '{title}'; $f.ShowInTaskbar = $false; [System.Windows.Forms.Application]::Run($f)"
        );
        let child = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &script])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn powershell");
        // Never leave the form behind, whatever fails below.
        struct Reap(std::process::Child);
        impl Drop for Reap {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let child = Reap(child);
        let pid = child.0.id();
        let pids: HashSet<u32> = [pid].into_iter().collect();
        let start = Instant::now();
        while main_window(&windows_of(&pids), true).is_none() && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(main_window(&windows_of(&pids), true).is_some(), "test window never appeared");
        let exe = apps_enum::process_image_path(pid).unwrap_or_default();
        let target = Target { exe, pids: pids.clone(), candidates: vec![title.clone()] };

        let before = shell_state();
        assert_eq!(open_target(&target), Ok(Outcome::Focused));
        let quit = quit_target(&target);
        let after = shell_state();
        assert_eq!(quit, Ok(Outcome::Closed));
        assert_eq!((before.0, before.1, before.2), (after.0, after.1, after.2), "the tray / overflow visibility changed");
        assert!(!after.1 && !after.2, "an overflow window is showing");
        assert_eq!(before.3, after.3, "the cursor moved");
        drop(child);
    }
}
