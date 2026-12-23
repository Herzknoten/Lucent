//! Live top-level windows (EnumWindows) + taskbar pinned shortcuts + HICON -> PNG icons.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RPC_E_CHANGED_MODE, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDC, GetObjectW, HBITMAP, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
    STGM_READ,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ILFree, IShellLinkW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_PIDL, SHGetFileInfoW, SHParseDisplayName,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, DI_MASK, DI_NORMAL, DestroyIcon, DrawIconEx, EnumChildWindows, EnumWindows, GCLP_HICON, GW_OWNER,
    GWL_EXSTYLE, GetClassLongPtrW, GetForegroundWindow, GetIconInfo, GetWindow, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, HICON, ICON_BIG, ICONINFO, IsIconic,
    IsWindowVisible, SMTO_ABORTIFHUNG, SHOW_WINDOW_CMD, SW_RESTORE, SW_SHOWNORMAL, SendMessageTimeoutW,
    SetForegroundWindow, ShowWindow, SwitchToThisWindow, WM_GETICON, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PCWSTR};

use super::{from_wide, sentinel, wide};
use crate::lru::LruCache;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppEntry {
    /// Stable id (`app_search::stable_key`) of the pin's target, or of the exe for unpinned running apps: a Store
    /// app's id leaves its version out, so `settings.appOrder` still matches after an update or a machine move.
    pub id: String,
    pub name: String,
    pub exe_path: Option<String>,
    pub icon_key: String,
    pub pinned_path: Option<String>,
    /// What Open / New window / Pin launch: the pin, the exe, or `shell:AppsFolder\<AUMID>` for a web app. None when
    /// nothing can start it again (a web app with no Start entry).
    pub launch_path: Option<String>,
    pub windows: Vec<AppWindow>,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppWindow {
    pub hwnd: i64,
    pub title: String,
    pub is_minimized: bool,
    pub is_active: bool,
}

pub(crate) struct RawWindow {
    pub hwnd: HWND,
    pub title: String,
    pub exe: String,
    /// AUMID of a packaged (Store / MSIX) process: its exe carries no usable icon, the AppsFolder entry does.
    pub aumid: Option<String>,
    /// The window's own AUMID when it is a web app inside a browser process (`own_app_id`): its own dock entry.
    pub app_id: Option<String>,
}

/// One Herzbar pin, in dock order. Persisted as JSON in `kv.pinned_apps`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pin {
    /// Launch target (.lnk / .exe / `shell:AppsFolder\<AUMID>`); also the dock id.
    pub target: String,
    pub name: String,
    pub icon_key: String,
    /// Executable matched against open windows. None for packaged AUMIDs: their windows stay unpinned entries.
    pub exe: Option<String>,
}

/// None until loaded from SQLite or seeded once from the Windows taskbar pins.
static PINS: Lazy<Mutex<Option<Vec<Pin>>>> = Lazy::new(|| Mutex::new(None));
/// Unpinned app keys in the order they first appeared, so focus (EnumWindows z-order) never reorders the dock.
static LAUNCH_ORDER: Lazy<Mutex<Vec<String>>> = Lazy::new(|| Mutex::new(Vec::new()));

pub fn set_pins(pins: Vec<Pin>) {
    *PINS.lock() = Some(pins);
}

pub fn pins() -> Vec<Pin> {
    if let Some(p) = PINS.lock().as_ref() {
        return p.clone();
    }
    let seed: Vec<Pin> = pinned_shortcuts()
        .into_iter()
        .map(|s| Pin { target: s.path.clone(), name: s.name, icon_key: s.path, exe: s.target })
        .collect();
    PINS.lock().get_or_insert(seed).clone()
}

/// Executable behind a launch target, for matching its windows.
pub fn target_exe(target: &str) -> Option<String> {
    let target = target.to_string();
    with_com(move || {
        if let Some(aumid) = target.strip_prefix(super::app_search::APPS_FOLDER_PREFIX) {
            known_folder_exe(aumid)
        } else if is_shortcut(&target) {
            resolve_shortcut(Path::new(&target))
        } else if target.to_ascii_lowercase().ends_with(".exe") {
            Some(target)
        } else {
            None
        }
    })
    .flatten()
}

struct PinnedShortcut {
    path: String,
    name: String,
    target: Option<String>,
}

/// Successful icon extractions only; failures are retried on the next request. Bounded: a long
/// session sees many short-lived windows, and each PNG data URL is several KB.
pub const ICON_CACHE_CAPACITY: usize = 64;
static ICON_CACHE: Lazy<Mutex<LruCache<String>>> = Lazy::new(|| Mutex::new(LruCache::new(ICON_CACHE_CAPACITY)));
static PINNED_CACHE: Lazy<Mutex<Option<(Instant, Vec<(String, String, Option<String>)>)>>> =
    Lazy::new(|| Mutex::new(None));

type StaJob = Box<dyn FnOnce() + Send>;

/// Dedicated single-threaded-apartment worker. Shell APIs (SHGetFileInfoW, IShellLinkW) require
/// an STA; Tauri's blocking pool threads may already be MTA, where those calls fail.
static STA: Lazy<Mutex<std::sync::mpsc::Sender<StaJob>>> = Lazy::new(|| {
    let (tx, rx) = std::sync::mpsc::channel::<StaJob>();
    std::thread::Builder::new()
        .name("lucent-shell-sta".into())
        .spawn(move || {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                eprintln!("[lucent] shell STA init failed: {hr:?}");
            }
            for job in rx {
                job();
            }
            unsafe { CoUninitialize() };
        })
        .expect("spawn shell STA thread");
    Mutex::new(tx)
});

/// Run `f` on the shell STA thread and wait for its result.
pub(crate) fn with_com<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    let job: StaJob = Box::new(move || {
        let _ = tx.send(f());
    });
    STA.lock().send(job).ok()?;
    rx.recv_timeout(Duration::from_secs(10)).ok()
}

pub fn process_image_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(handle);
        ok.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

pub fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// A window where Richard talks to Claude (the green "session finished" glow clears when one comes to the front):
/// the Claude app, a browser tab titled Claude, or a terminal running Claude Code (its title says Claude or starts
/// with Claude Code's ✳ mark).
pub fn claude_window(exe_file: &str, title: &str) -> bool {
    let exe = exe_file.to_ascii_lowercase();
    let exe = exe.strip_suffix(".exe").unwrap_or(&exe);
    let t = title.to_lowercase();
    match exe {
        "claude" => true,
        "chrome" | "msedge" | "vivaldi" | "firefox" | "brave" | "arc" | "opera" => t.contains("claude"),
        "windowsterminal" | "wt" | "conhost" | "openconsole" | "pwsh" | "powershell" | "cmd" | "alacritty" | "wezterm-gui"
        | "code" | "cursor" | "ssh" | "mintty" | "tabby" | "warp" => t.contains("claude") || title.trim_start().starts_with('✳'),
        _ => false,
    }
}

/// Which Claude session a window shows: None, not a Claude window; Some(None), any (the Claude app's main window
/// titled "Claude", a browser tab, a terminal); Some(Some(title)), a session popped out of the Claude app into its own
/// window, which is titled with the session's name (seen on Richard's laptop, 2026-12-09).
pub fn claude_session_of(exe_file: &str, title: &str) -> Option<Option<String>> {
    if !claude_window(exe_file, title) {
        return None;
    }
    let exe = exe_file.to_ascii_lowercase();
    let t = title.trim();
    Some((exe.trim_end_matches(".exe") == "claude" && !t.is_empty() && t != "Claude").then(|| t.to_string()))
}

/// Pure: a window title and a session title name the same session (equal, or one cut short of the other; the
/// status feed cuts titles at 60 characters), as the frontend's `sameSession`.
pub fn same_session(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.to_lowercase().replace('…', " ").split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches("...").trim().to_string();
    let (x, y) = (norm(a), norm(b));
    !x.is_empty() && !y.is_empty() && (x == y || x.starts_with(&y) || y.starts_with(&x))
}

/// Brings up the window showing a Claude session (Win+Alt+C, a session dot or row). Never a browser (Richard,
/// 2026-12-10: « i dont ever want web they shodl all be accessible via winowed sessions »): the session's own window
/// (popped out of the Claude app, or a terminal titled with it) first, then the app's claude://code link to it,
/// else the Claude app's main window. Returns
/// "window" when the session itself is in front, "link" when the app was asked to open it, "picked" when it was
/// clicked in the app's session list, "app" when only the Claude app could be brought up.
pub fn focus_claude_session(title: &str, desktop: Option<&str>, needs_input: bool, ring: bool) -> Result<&'static str, String> {
    let lit = |h: HWND| {
        if ring {
            super::highlight::show(h);
        }
    };
    let browser = |exe: &str| matches!(exe.to_ascii_lowercase().trim_end_matches(".exe"), "chrome" | "msedge" | "vivaldi" | "firefox" | "brave" | "arc" | "opera");
    let is_app = |exe: &str| exe.to_ascii_lowercase().trim_end_matches(".exe") == "claude";
    let mut app = None;
    for w in enumerate_windows() {
        let exe = w.exe.rsplit(['\\', '/']).next().unwrap_or(&w.exe).to_string();
        if browser(&exe) {
            continue;
        }
        match claude_window_session(w.hwnd) {
            Some(Some(t)) if same_session(&t, title) => {
                restore_and_focus(w.hwnd);
                lit(w.hwnd);
                return Ok("window");
            }
            Some(_) if same_session(&w.title, title) => {
                restore_and_focus(w.hwnd);
                lit(w.hwnd);
                return Ok("window");
            }
            Some(None) if app.is_none() && is_app(&exe) => app = Some(w.hwnd),
            _ => {}
        }
    }
    // The Claude app's own link to the session (its jump list uses these; peer-verified in app.asar 2026-12-10).
    if let Some(id) = desktop.filter(|d| crate::providers::claude_local::desktop_id(d)) {
        let link = if needs_input { format!("claude://code/needs-input?session={id}") } else { format!("claude://code/{id}") };
        if shell_open(&link, None).is_ok() {
            if ring {
                super::highlight::show_when_claude_comes_up();
            }
            return Ok("link");
        }
    }
    // A cloud or Remote Control session: claude://code/session_… (2026-12-12). The app ignores it while it has no
    // session host, so when its window has not switched to the session within 3 s, pick it in the sidebar.
    if let Some(id) = desktop.filter(|d| crate::providers::claude_local::cloud_id(d)) {
        if shell_open(&format!("claude://code/{id}"), None).is_ok() {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(250));
                if let Some(h) = claude_app_window() {
                    if claude_window_session(h).flatten().is_some_and(|t| same_session(&t, title)) {
                        lit(h);
                        return Ok("link");
                    }
                }
            }
            if let Some(h) = claude_app_window().or(app) {
                restore_and_focus(h);
                let picked = pick_in_claude_app(h, title);
                lit(h);
                // The link may well have worked even if the title never said so: no toast either way.
                return Ok(if picked { "picked" } else { "link" });
            }
        }
    }
    if let Some(h) = app {
        restore_and_focus(h);
        // No link for it (a cloud session, a CLI one): pick it in the app's own session list (Richard, 2026-12-12:
        // « cant u just get me tyo that session »).
        let picked = pick_in_claude_app(h, title);
        lit(h);
        return Ok(if picked { "picked" } else { "app" });
    }
    Err("The Claude app is not open".into())
}

fn bstr(r: windows::core::Result<windows::core::BSTR>) -> String {
    r.map(|b| b.to_string()).unwrap_or_default()
}

/// Pure: how well a list entry's accessible name names the session (0 = not it). Exact (spacing and case aside)
/// beats a prefix, and a prefix only counts for a long enough title, so « Herzbar » never picks « Herzbar fork… ».
pub fn session_name_score(name: &str, title: &str) -> u8 {
    let norm = |s: &str| s.to_lowercase().replace('…', " ").split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches("...").trim().to_string();
    let (n, t) = (norm(name), norm(title));
    if n.is_empty() || t.is_empty() {
        0
    } else if n == t {
        100
    } else if t.chars().count() >= 12 && (n.starts_with(&t) || t.starts_with(&n) && n.chars().count() >= 12) {
        60
    } else {
        0
    }
}

/// Clicks the session's entry in the Claude app's sidebar through UI Automation (Invoke, Select, or the default
/// action of it or its nearest ancestor). Only entries in the window's left part count (the sidebar, not the open
/// chat's heading). Chromium builds its accessibility tree on the first ask, so it looks a few times.
fn pick_in_claude_app(hwnd: HWND, title: &str) -> bool {
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern,
        IUIAutomationSelectionItemPattern, TreeScope_Descendants, UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId, UIA_SelectionItemPatternId,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    unsafe {
        let _ = CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        let Ok(uia) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) else { return false };
        let mut win = windows::Win32::Foundation::RECT::default();
        if GetWindowRect(hwnd, &mut win).is_err() {
            return false;
        }
        let sidebar_edge = win.left + (win.right - win.left) * 45 / 100;
        let act = |el: &IUIAutomationElement| -> bool {
            if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) {
                if p.Invoke().is_ok() {
                    return true;
                }
            }
            if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) {
                if p.Select().is_ok() {
                    return true;
                }
            }
            false
        };
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(2_500) {
            let Ok(root) = uia.ElementFromHandle(hwnd) else { return false };
            let Ok(cond) = uia.CreateTrueCondition() else { return false };
            if let Ok(all) = root.FindAll(TreeScope_Descendants, &cond) {
                let n = all.Length().unwrap_or(0).min(20_000);
                let mut best: Option<(u8, IUIAutomationElement)> = None;
                for i in 0..n {
                    let Ok(el) = all.GetElement(i) else { continue };
                    let score = session_name_score(&bstr(el.CurrentName()), title);
                    if score == 0 || best.as_ref().is_some_and(|(b, _)| *b >= score) {
                        continue;
                    }
                    let r = el.CurrentBoundingRectangle().unwrap_or_default();
                    if r.right > r.left && r.left > sidebar_edge {
                        continue; // the chat's own heading, not a sidebar entry
                    }
                    best = Some((score, el));
                }
                if let Some((_, el)) = best {
                    // It, or the nearest of up to four ancestors, that can be clicked.
                    let walker = uia.ControlViewWalker().ok();
                    let mut cur = Some(el.clone());
                    for _ in 0..5 {
                        let Some(e) = cur.take() else { break };
                        if act(&e) {
                            return true;
                        }
                        cur = walker.as_ref().and_then(|w| w.GetParentElement(&e).ok());
                    }
                    if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId) {
                        return p.DoDefaultAction().is_ok();
                    }
                    return false;
                }
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        false
    }
}

/// The Claude app's main window (not a popped-out session, not a browser), if it is open.
fn claude_app_window() -> Option<HWND> {
    enumerate_windows().into_iter().find_map(|w| {
        let exe = w.exe.rsplit(['\\', '/']).next().unwrap_or(&w.exe).to_ascii_lowercase();
        (exe.trim_end_matches(".exe") == "claude" && claude_window_session(w.hwnd).is_some()).then_some(w.hwnd)
    })
}

fn restore_and_focus(h: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, ShowWindow};
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
    }
    focus(h);
}

pub fn claude_window_session(hwnd: HWND) -> Option<Option<String>> {
    let path = process_image_path(window_pid(hwnd))?;
    let file = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string();
    claude_session_of(&file, &window_title(hwnd))
}

pub fn window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let copied = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied.max(0) as usize])
    }
}

pub fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, std::mem::size_of::<u32>() as u32)
            .is_ok()
            && cloaked != 0
    }
}

/// Taskbar-eligible: visible, unowned (or WS_EX_APPWINDOW), not a tool window, not cloaked, titled.
fn is_taskbar_window(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || is_cloaked(hwnd) {
            return false;
        }
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if ex_style & WS_EX_TOOLWINDOW.0 != 0 {
            return false;
        }
        let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
        if !owner.is_invalid() && ex_style & WS_EX_APPWINDOW.0 == 0 {
            return false;
        }
        if ex_style & WS_EX_NOACTIVATE.0 != 0 && ex_style & WS_EX_APPWINDOW.0 == 0 {
            return false;
        }
        GetWindowTextLengthW(hwnd) > 0
    }
}

unsafe extern "system" fn enum_child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = unsafe { &mut *(lparam.0 as *mut (u32, Option<u32>)) };
    let pid = window_pid(hwnd);
    if pid != state.0 {
        state.1 = Some(pid);
        return BOOL(0);
    }
    BOOL(1)
}

/// UWP apps are hosted by ApplicationFrameHost.exe; the real process owns a child CoreWindow.
fn resolve_uwp_pid(hwnd: HWND, host_pid: u32) -> Option<u32> {
    let mut state: (u32, Option<u32>) = (host_pid, None);
    unsafe {
        let _ = EnumChildWindows(Some(hwnd), Some(enum_child_proc), LPARAM(&mut state as *mut _ as isize));
    }
    state.1
}

/// Application User Model ID of a packaged process (None for classic desktop apps). Windows 8+.
fn process_aumid(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
    use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut len = 0u32;
        let first = GetApplicationUserModelId(handle, &mut len, None);
        let out = if first == ERROR_INSUFFICIENT_BUFFER && len > 0 {
            let mut buf = vec![0u16; len as usize];
            if GetApplicationUserModelId(handle, &mut len, Some(windows::core::PWSTR(buf.as_mut_ptr()))).is_ok() {
                Some(from_wide(&buf))
            } else {
                None
            }
        } else {
            None
        };
        let _ = CloseHandle(handle);
        out.filter(|s| !s.is_empty())
    }
}

/// PKEY_AppUserModel_ID, the AUMID a window may set for itself (Windows' taskbar groups by it first).
const PKEY_APP_USER_MODEL_ID: windows::Win32::Foundation::PROPERTYKEY =
    windows::Win32::Foundation::PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };

/// The AUMID a window set for itself, e.g. `Chrome._crx_<id>` for a Chromium web app. Needs COM on this thread.
fn window_aumid(hwnd: HWND) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let value = store.GetValue(&PKEY_APP_USER_MODEL_ID).ok()?;
        let text = PropVariantToStringAlloc(&value).ok()?;
        let id = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as *const core::ffi::c_void));
        Some(id).filter(|s| !s.is_empty())
    }
}

/// A window's own app identity when it is not its process's: a web app (PWA) drawn by a browser process, as
/// `<Browser>._crx_<id>` (installed from the browser) or the `Package!App` of one installed from the Store. Windows'
/// taskbar shows those as apps of their own; a browser's ordinary windows (`Chrome`, `MSEdge…`) carry neither marker.
pub(crate) fn own_app_id(window: Option<String>, process: Option<&str>) -> Option<String> {
    let id = window?;
    let app = id.contains("_crx_") || id.contains('!');
    (app && !process.is_some_and(|p| p.eq_ignore_ascii_case(&id))).then_some(id)
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let out = unsafe { &mut *(lparam.0 as *mut Vec<RawWindow>) };
    if !is_taskbar_window(hwnd) {
        return BOOL(1);
    }
    let pid = window_pid(hwnd);
    if pid == unsafe { GetCurrentProcessId() } {
        return BOOL(1);
    }
    let mut pid = pid;
    let mut exe = process_image_path(pid).unwrap_or_default();
    if exe.to_ascii_lowercase().ends_with("applicationframehost.exe") {
        if let Some(real_pid) = resolve_uwp_pid(hwnd, pid) {
            if let Some(real) = process_image_path(real_pid) {
                exe = real;
                pid = real_pid;
            }
        }
    }
    let aumid = process_aumid(pid);
    let app_id = own_app_id(window_aumid(hwnd), aumid.as_deref());
    out.push(RawWindow { hwnd, title: window_title(hwnd), exe, aumid, app_id });
    BOOL(1)
}

pub(crate) fn enumerate_windows() -> Vec<RawWindow> {
    use windows::Win32::System::Com::COINIT_MULTITHREADED;
    let mut out: Vec<RawWindow> = Vec::new();
    unsafe {
        // `window_aumid` needs COM; a thread that already has an apartment keeps it (RPC_E_CHANGED_MODE).
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = EnumWindows(Some(enum_windows_proc), LPARAM(&mut out as *mut _ as isize));
        if com.is_ok() {
            CoUninitialize();
        }
    }
    out
}

static START_NAMES: Lazy<Mutex<LruCache<String>>> = Lazy::new(|| Mutex::new(LruCache::new(32)));

/// Start's name for an AUMID (`Chrome._crx_<id>` -> "TikTok"), None when Start has no such app. Cached, misses too.
fn start_name(aumid: &str) -> Option<String> {
    if let Some(hit) = START_NAMES.lock().get(aumid) {
        return Some(hit).filter(|n| !n.is_empty());
    }
    let path = format!("{}{aumid}", super::app_search::APPS_FOLDER_PREFIX);
    // None: the shell thread did not answer in time, so nothing is cached.
    let name = with_com(move || {
        use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY};
        let wpath = wide(&path);
        let item: IShellItem = unsafe { SHCreateItemFromParsingName(PCWSTR(wpath.as_ptr()), None) }.ok()?;
        super::app_search::shell_display_name(&item, SIGDN_NORMALDISPLAY)
    })?;
    START_NAMES.lock().insert(aumid.to_string(), name.clone().unwrap_or_default());
    name
}

/// A web app id (`own_app_id`) that Start lists: launchable as `shell:AppsFolder\<id>` although the launcher index
/// lists its Start shortcut under the same name instead.
pub fn web_app_in_start(aumid: &str) -> bool {
    aumid.contains("_crx_") && start_name(aumid).is_some()
}

fn pinned_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| {
        PathBuf::from(a).join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar")
    })
}

pub(crate) fn resolve_shortcut(path: &Path) -> Option<String> {
    shortcut_target_and_args(path).map(|(target, _)| target)
}

/// Target and arguments of a `.lnk` (a browser shortcut may carry `--profile-directory="Profile 1"`).
fn shortcut_target_and_args(path: &Path) -> Option<(String, String)> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = windows::core::Interface::cast(&link).ok()?;
        let wpath = wide(&path.to_string_lossy());
        persist.Load(PCWSTR(wpath.as_ptr()), STGM_READ).ok()?;
        let mut buf = vec![0u16; 1024];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let target = from_wide(&buf);
        let mut args = vec![0u16; 2048];
        let _ = link.GetArguments(&mut args);
        if target.is_empty() { None } else { Some((target, from_wide(&args))) }
    }
}

fn pinned_shortcuts() -> Vec<PinnedShortcut> {
    {
        let cache = PINNED_CACHE.lock();
        if let Some((at, items)) = cache.as_ref() {
            if at.elapsed() < Duration::from_secs(30) {
                return items
                    .iter()
                    .map(|(p, n, t)| PinnedShortcut { path: p.clone(), name: n.clone(), target: t.clone() })
                    .collect();
            }
        }
    }
    let mut items: Vec<(String, String, Option<String>)> = Vec::new();
    if let Some(dir) = pinned_dir() {
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut paths: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().map(|x| x.eq_ignore_ascii_case("lnk")).unwrap_or(false))
                .collect();
            paths.sort();
            let resolved = with_com(move || {
                paths
                    .into_iter()
                    .map(|path| {
                        let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                        let target = resolve_shortcut(&path);
                        (path.to_string_lossy().to_string(), name, target)
                    })
                    .collect::<Vec<_>>()
            });
            items = resolved.unwrap_or_default();
        }
    }
    *PINNED_CACHE.lock() = Some((Instant::now(), items.clone()));
    items.into_iter().map(|(path, name, target)| PinnedShortcut { path, name, target }).collect()
}

pub(crate) fn display_name(exe: &str, fallback_title: &str) -> String {
    Path::new(exe)
        .file_stem()
        .map(|s| {
            let mut name = s.to_string_lossy().to_string();
            if let Some(first) = name.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            name
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_title.to_string())
}

/// Pure. Build 148 (Richard, 2026-12-14: « make sure it is Outlook instead of Olk, and other apps the same way »):
/// the name an app icon shows. `auto` is the name made from the file name ("Olk", "WINWORD"); a `stored` name that
/// differs from it was chosen (a shortcut's name, a Start name) and stays. Otherwise the Start name of a Store app,
/// else the program's own product name unless that is a sentence (Notepad++ ships one), else the file name.
pub(crate) fn shown_name(stored: &str, auto: &str, start: Option<&str>, product: Option<&str>) -> String {
    if !stored.is_empty() && !stored.eq_ignore_ascii_case(auto) {
        return stored.to_string();
    }
    let usable = |n: &&str| !n.trim().is_empty() && n.chars().count() <= 32;
    start.filter(usable).or(product.filter(usable)).unwrap_or(if stored.is_empty() { auto } else { stored }).trim().to_string()
}

/// `shown_name` for the executable `exe` (a pin's or a running app's).
fn app_name(stored: &str, exe: &str) -> String {
    let auto = display_name(exe, "");
    if exe.is_empty() || (!stored.is_empty() && !stored.eq_ignore_ascii_case(&auto)) {
        return stored.to_string();
    }
    let start = super::app_search::packaged_app(exe).map(|(_, name)| name);
    // A Store app's file may be gone after an update (its path holds the version): no file to read a name from.
    let product = if start.is_none() && Path::new(exe).exists() { Some(friendly_name(exe)) } else { None };
    shown_name(stored, &auto, start.as_deref(), product.as_deref())
}

static FRIENDLY_CACHE: Lazy<Mutex<LruCache<String>>> = Lazy::new(|| Mutex::new(LruCache::new(ICON_CACHE_CAPACITY)));

/// The executable's own product name (version-info `FileDescription`, e.g. "Google Chrome"), falling
/// back to the capitalized file stem. Cached in a bounded LRU.
pub fn friendly_name(exe: &str) -> String {
    if let Some(hit) = FRIENDLY_CACHE.lock().get(exe) {
        return hit;
    }
    let name = version_description(exe).unwrap_or_else(|| display_name(exe, ""));
    FRIENDLY_CACHE.lock().insert(exe.to_string(), name.clone());
    name
}

fn version_description(exe: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    if exe.is_empty() {
        return None;
    }
    let wexe = wide(exe);
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(wexe.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(wexe.as_ptr()), None, size, data.as_mut_ptr() as *mut _).ok()?;
        // First language/codepage pair, then that block's FileDescription.
        let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let translation = wide(r"\VarFileInfo\Translation");
        let mut pairs: Vec<(u16, u16)> = Vec::new();
        if VerQueryValueW(data.as_ptr() as *const _, PCWSTR(translation.as_ptr()), &mut ptr, &mut len).as_bool() && len >= 4 {
            let words = std::slice::from_raw_parts(ptr as *const u16, (len / 2) as usize);
            pairs.extend(words.chunks_exact(2).map(|w| (w[0], w[1])));
        }
        pairs.extend([(0x0409, 0x04B0), (0x0409, 0x04E4), (0x040C, 0x04B0)]);
        for (lang, cp) in pairs {
            let key = wide(&format!(r"\StringFileInfo\{lang:04x}{cp:04x}\FileDescription"));
            if VerQueryValueW(data.as_ptr() as *const _, PCWSTR(key.as_ptr()), &mut ptr, &mut len).as_bool() && len > 1 {
                let text = from_wide(std::slice::from_raw_parts(ptr as *const u16, len as usize)).trim().to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

/// Pinned shortcuts first (with any matching running windows), then unpinned running apps grouped by exe.
/// Sorts `groups` by first appearance: closed apps leave `order`, new ones join at the end.
fn stable_order<T>(order: &mut Vec<String>, groups: &mut [(String, T)]) {
    order.retain(|k| groups.iter().any(|(g, _)| g == k));
    for (k, _) in groups.iter() {
        if !order.contains(k) {
            order.push(k.clone());
        }
    }
    groups.sort_by_key(|(k, _)| order.iter().position(|o| o == k));
}

#[cfg(test)]
mod order_tests {
    use super::stable_order;

    fn keys(g: &[(String, ())]) -> Vec<&str> {
        g.iter().map(|(k, _)| k.as_str()).collect()
    }

    #[test]
    fn focus_never_reorders_and_new_apps_append() {
        let mut order = Vec::new();
        let mut g: Vec<(String, ())> = vec![("a".into(), ()), ("b".into(), ())];
        stable_order(&mut order, &mut g);
        assert_eq!(keys(&g), ["a", "b"]);
        // b focused -> first in z-order; c launched.
        let mut g: Vec<(String, ())> = vec![("c".into(), ()), ("b".into(), ()), ("a".into(), ())];
        stable_order(&mut order, &mut g);
        assert_eq!(keys(&g), ["a", "b", "c"]);
        // a closed and reopened -> goes to the end.
        let mut g: Vec<(String, ())> = vec![("b".into(), ()), ("c".into(), ())];
        stable_order(&mut order, &mut g);
        let mut g: Vec<(String, ())> = vec![("a".into(), ()), ("c".into(), ()), ("b".into(), ())];
        stable_order(&mut order, &mut g);
        assert_eq!(keys(&g), ["b", "c", "a"]);
    }
}

pub fn list_apps() -> Vec<AppEntry> {
    let raw = enumerate_windows();
    let tracked = sentinel::last_external_foreground();
    let foreground = unsafe { GetForegroundWindow() };
    let fg_raw = if window_pid(foreground) == unsafe { GetCurrentProcessId() } { tracked } else { foreground.0 as isize };

    let to_window = |w: &RawWindow| AppWindow {
        hwnd: w.hwnd.0 as i64,
        title: w.title.clone(),
        is_minimized: unsafe { IsIconic(w.hwnd).as_bool() },
        is_active: w.hwnd.0 as isize == fg_raw,
    };

    let mut used = vec![false; raw.len()];
    let mut out = Vec::new();

    for pin in pins() {
        let pin_aumid = pin.target.strip_prefix(super::app_search::APPS_FOLDER_PREFIX);
        let mut windows = Vec::new();
        for (i, w) in raw.iter().enumerate() {
            if !used[i] && pin_claims(pin.exe.as_deref(), pin_aumid, w) {
                used[i] = true;
                windows.push(to_window(w));
            }
        }
        let is_active = windows.iter().any(|w| w.is_active);
        let live = live_target(&pin.target, pin.exe.as_deref());
        let icon_key = if gone(&pin.icon_key) { live.clone() } else { pin.icon_key };
        out.push(AppEntry {
            id: super::app_search::stable_key(&pin.target),
            name: app_name(&pin.name, pin.exe.as_deref().unwrap_or_default()),
            exe_path: pin.exe,
            icon_key,
            launch_path: Some(live),
            pinned_path: Some(pin.target),
            windows,
            is_active,
        });
    }

    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, w) in raw.iter().enumerate() {
        if used[i] {
            continue;
        }
        let key = match (&w.app_id, w.exe.is_empty()) {
            (Some(id), _) => super::app_search::stable_key(&format!("{}{id}", super::app_search::APPS_FOLDER_PREFIX)),
            (None, true) => format!("hwnd:{}", w.hwnd.0 as i64),
            // A Store app's exe path holds its version: the key leaves it out, so its place survives updates.
            (None, false) => super::app_search::stable_key(&w.exe),
        };
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, idx)) => idx.push(i),
            None => groups.push((key, vec![i])),
        }
    }
    stable_order(&mut LAUNCH_ORDER.lock(), &mut groups);
    for (key, indices) in groups {
        let first = &raw[indices[0]];
        let windows: Vec<AppWindow> = indices.iter().map(|&i| to_window(&raw[i])).collect();
        let is_active = windows.iter().any(|w| w.is_active);
        let exe_path = if first.exe.is_empty() { None } else { Some(first.exe.clone()) };
        let (name, icon_key, launch_path) = match &first.app_id {
            Some(id) => {
                let entry = format!("{}{id}", super::app_search::APPS_FOLDER_PREFIX);
                match start_name(id) {
                    Some(name) => (name, entry.clone(), Some(entry)),
                    // Not in Start: the window's own icon and title, and nothing to launch (its browser would open).
                    None => (first.title.clone(), format!("hwnd:{}", first.hwnd.0 as i64), None),
                }
            }
            None => (
                match app_name("", &first.exe) {
                    name if name.is_empty() => first.title.clone(),
                    name => name,
                },
                match (&first.aumid, first.exe.is_empty()) {
                    (Some(aumid), _) => format!("{}{aumid}", super::app_search::APPS_FOLDER_PREFIX),
                    (None, true) => format!("hwnd:{}", first.hwnd.0 as i64),
                    (None, false) => first.exe.clone(),
                },
                exe_path.clone(),
            ),
        };
        out.push(AppEntry { id: key, name, exe_path, icon_key, pinned_path: None, launch_path, windows, is_active });
    }
    out
}

/// A file key (shortcut / exe) whose file is not there: a Store app's old version folder, or a taskbar shortcut
/// that came over from another machine (2026-12-19). AppsFolder and window keys are not files.
fn gone(key: &str) -> bool {
    !(key.is_empty() || key.starts_with("hwnd:") || key.starts_with(super::app_search::APPS_FOLDER_PREFIX) || Path::new(key).exists())
}

/// What a pin opens and shows today. Its own target while that exists; otherwise its Store app by app id (which no
/// update changes), else its executable when that is still there, else the stale target (Open then reports it).
fn live_target(target: &str, exe: Option<&str>) -> String {
    if !gone(target) {
        return target.to_string();
    }
    super::app_search::packaged_target(target)
        .or_else(|| exe.and_then(super::app_search::packaged_target))
        .or_else(|| exe.filter(|e| !gone(e)).map(str::to_string))
        .unwrap_or_else(|| target.to_string())
}

/// A pin collects the windows of its executable, or of its AUMID for a `shell:AppsFolder` pin (Store apps, web apps).
/// A web app window belongs to its own pin only, never to its browser's.
fn pin_claims(pin_exe: Option<&str>, pin_aumid: Option<&str>, w: &RawWindow) -> bool {
    let aumid_is = |id: Option<&str>| matches!((pin_aumid, id), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b));
    match w.app_id.as_deref() {
        Some(id) => aumid_is(Some(id)),
        None => {
            // Build 147: a Store app's exe path holds its version, so a pin from before an update still owns the
            // windows of the updated app (same package family).
            let same_package = || matches!((pin_exe.and_then(super::app_search::package_family), super::app_search::package_family(&w.exe)), (Some(a), Some(b)) if a.eq_ignore_ascii_case(&b));
            pin_exe.is_some_and(|e| e.eq_ignore_ascii_case(&w.exe)) || aumid_is(w.aumid.as_deref()) || same_package()
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Icons
// ---------------------------------------------------------------------------------------------

struct DibCanvas {
    dc: windows::Win32::Graphics::Gdi::HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    size: i32,
}

impl DibCanvas {
    unsafe fn new(size: i32) -> Option<DibCanvas> {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size,
                    biHeight: -size,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bitmap = match CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) => b,
                Err(_) => {
                    let _ = DeleteDC(dc);
                    return None;
                }
            };
            let old = SelectObject(dc, bitmap.into());
            std::ptr::write_bytes(bits as *mut u8, 0, (size * size * 4) as usize);
            Some(DibCanvas { dc, bitmap, old, bits: bits as *mut u8, size })
        }
    }

    fn pixels(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.bits, (self.size * self.size * 4) as usize) }
    }
}

impl Drop for DibCanvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Native icon size from GetIconInfo (falls back to 32).
fn icon_size(icon: HICON) -> i32 {
    unsafe {
        let mut info = ICONINFO::default();
        if GetIconInfo(icon, &mut info).is_err() {
            return 32;
        }
        let source = if !info.hbmColor.is_invalid() { info.hbmColor } else { info.hbmMask };
        let mut bm = BITMAP::default();
        let got = GetObjectW(source.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _));
        let mut size = if got > 0 { bm.bmWidth } else { 32 };
        if info.hbmColor.is_invalid() {
            // Monochrome icon: mask holds AND + XOR halves stacked vertically.
            size = bm.bmWidth;
        }
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor.into());
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask.into());
        }
        size.clamp(16, 256)
    }
}

/// Render an HICON into straight-alpha RGBA and encode as PNG.
pub fn hicon_to_png(icon: HICON) -> Option<Vec<u8>> {
    hicon_to_png_at(icon, icon_size(icon).min(64).max(32))
}

/// An icon drawn at `size` px (an icon extracted at that size is drawn 1:1).
fn hicon_to_png_at(icon: HICON, size: i32) -> Option<Vec<u8>> {
    unsafe {
        let color = DibCanvas::new(size)?;
        DrawIconEx(color.dc, 0, 0, icon, size, size, 0, None, DI_NORMAL).ok()?;
        let mut rgba = Vec::with_capacity((size * size * 4) as usize);
        let px = color.pixels();
        let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);

        let mask_pixels = if has_alpha {
            None
        } else {
            let mask = DibCanvas::new(size)?;
            DrawIconEx(mask.dc, 0, 0, icon, size, size, 0, None, DI_MASK).ok()?;
            Some(mask.pixels().to_vec())
        };

        for (i, p) in px.chunks_exact(4).enumerate() {
            let (b, g, r) = (p[0], p[1], p[2]);
            let a = match &mask_pixels {
                None => p[3],
                // Mask: black = opaque, white = transparent.
                Some(m) => if m[i * 4] == 0 { 255 } else { 0 },
            };
            if has_alpha && a > 0 && a < 255 {
                // DIB from DrawIconEx is premultiplied; un-premultiply for PNG.
                let un = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                rgba.extend_from_slice(&[un(r), un(g), un(b), a]);
            } else {
                rgba.extend_from_slice(&[r, g, b, a]);
            }
        }

        let img = image::RgbaImage::from_raw(size as u32, size as u32, rgba)?;
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        Some(png)
    }
}

fn file_icon(path: &str) -> Option<HICON> {
    let wpath = wide(path);
    let mut info = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(wpath.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if ok != 0 && !info.hIcon.is_invalid() { Some(info.hIcon) } else { None }
}

/// Icon of a shell namespace item that has no file path, e.g. `shell:AppsFolder\<AUMID>` for a
/// packaged (MSIX / Store) app. Must run on the STA thread.
fn shell_item_icon(parsing_name: &str) -> Option<HICON> {
    let wname = wide(parsing_name);
    unsafe {
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(wname.as_ptr()), None, &mut pidl, 0, None).ok()?;
        if pidl.is_null() {
            return None;
        }
        let icon = pidl_icon(pidl);
        ILFree(Some(pidl as *const ITEMIDLIST));
        icon
    }
}

unsafe fn pidl_icon(pidl: *const ITEMIDLIST) -> Option<HICON> {
    let mut info = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(pidl as *const u16),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if ok != 0 && !info.hIcon.is_invalid() { Some(info.hIcon) } else { None }
}

/// The app's own icon for a `.lnk`, without Windows' shortcut-arrow overlay: the shortcut's custom
/// icon location if it has one, else the icon of the item it points to (an exe, File Explorer, a
/// packaged app's AppsFolder entry). Asking the shell for the `.lnk` itself is what adds the arrow.
/// Must run on the STA thread.
/// A shortcut's own icon at `px`, as PNG: its custom icon location extracted at that size, else the shell's rendering
/// of the item it points to (no shortcut arrow). Must run on the STA thread.
fn shortcut_png(path: &str, px: i32) -> Option<Vec<u8>> {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromIDList, SHDefExtractIconW};
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = windows::core::Interface::cast(&link).ok()?;
        let wpath = wide(path);
        persist.Load(PCWSTR(wpath.as_ptr()), STGM_READ).ok()?;
        let mut raw = vec![0u16; 1024];
        let mut index = 0i32;
        if link.GetIconLocation(&mut raw, &mut index).is_ok() && raw[0] != 0 {
            let mut expanded = vec![0u16; 1024];
            let n = ExpandEnvironmentStringsW(PCWSTR(raw.as_ptr()), Some(&mut expanded));
            let file = if n > 0 && (n as usize) <= expanded.len() { expanded } else { raw };
            let mut icon = HICON::default();
            if SHDefExtractIconW(PCWSTR(file.as_ptr()), index, 0, Some(&mut icon), None, px as u32).is_ok() && !icon.is_invalid() {
                let png = hicon_to_png_at(icon, px);
                let _ = DestroyIcon(icon);
                if png.is_some() {
                    return png;
                }
            }
        }
        let pidl = link.GetIDList().ok()?;
        if pidl.is_null() {
            return None;
        }
        let factory: Option<IShellItemImageFactory> = SHCreateItemFromIDList(pidl as *const ITEMIDLIST).ok();
        ILFree(Some(pidl as *const ITEMIDLIST));
        factory_png(&factory?, px)
    }
}

fn shortcut_target_icon(path: &str) -> Option<HICON> {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows::Win32::UI::Shell::SHDefExtractIconW;
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = windows::core::Interface::cast(&link).ok()?;
        let wpath = wide(path);
        persist.Load(PCWSTR(wpath.as_ptr()), STGM_READ).ok()?;

        let mut raw = vec![0u16; 1024];
        let mut index = 0i32;
        if link.GetIconLocation(&mut raw, &mut index).is_ok() && raw[0] != 0 {
            let mut expanded = vec![0u16; 1024];
            let n = ExpandEnvironmentStringsW(PCWSTR(raw.as_ptr()), Some(&mut expanded));
            let file = if n > 0 && (n as usize) <= expanded.len() { expanded } else { raw };
            let mut icon = HICON::default();
            if SHDefExtractIconW(PCWSTR(file.as_ptr()), index, 0, Some(&mut icon), None, 64).is_ok() && !icon.is_invalid() {
                return Some(icon);
            }
        }

        let pidl = link.GetIDList().ok()?;
        if pidl.is_null() {
            return None;
        }
        let icon = pidl_icon(pidl);
        ILFree(Some(pidl as *const ITEMIDLIST));
        icon
    }
}

fn is_shortcut(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
}

fn window_icon(hwnd: HWND) -> Option<HICON> {
    unsafe {
        let mut result: usize = 0;
        SendMessageTimeoutW(hwnd, WM_GETICON, WPARAM(ICON_BIG as usize), LPARAM(0), SMTO_ABORTIFHUNG, 60, Some(&mut result));
        if result == 0 {
            result = GetClassLongPtrW(hwnd, GCLP_HICON);
        }
        if result == 0 { None } else { Some(HICON(result as *mut core::ffi::c_void)) }
    }
}

/// 64x64 PNG of a shell item (`shell:AppsFolder\<AUMID>`, an `.exe`) via IShellItemImageFactory:
/// packaged apps' real tile artwork instead of SHGetFileInfo's 32 px icon. Must run on the STA thread.
fn shell_image_png(parsing_name: &str, px: i32) -> Option<Vec<u8>> {
    use windows::Win32::System::Com::IBindCtx;
    use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName};
    let wname = wide(parsing_name);
    let factory: IShellItemImageFactory = unsafe { SHCreateItemFromParsingName(PCWSTR(wname.as_ptr()), None::<&IBindCtx>) }.ok()?;
    factory_png(&factory, px)
}

/// The shell's own rendering of an item's icon at exactly `px` device pixels (Richard, 2026-12-10: the Windows
/// taskbar's icons « felt more high res and more premium »): the shell picks the icon's best frame for that size,
/// as the taskbar does, instead of a 32 px icon stretched by the browser. Must run on the STA thread.
fn factory_png(factory: &windows::Win32::UI::Shell::IShellItemImageFactory, px: i32) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::GetDIBits;
    use windows::Win32::UI::Shell::{SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY};
    unsafe {
        let bmp = factory.GetImage(SIZE { cx: px, cy: px }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let mut bm = BITMAP::default();
        let got = GetObjectW(bmp.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _));
        let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
        let mut pixels = vec![0u8; (w.max(0) * h * 4) as usize];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = GetDC(None);
        let lines = if got > 0 && w > 0 && h > 0 {
            GetDIBits(dc, bmp, 0, h as u32, Some(pixels.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS)
        } else {
            0
        };
        ReleaseDC(None, dc);
        let _ = DeleteObject(bmp.into());
        if lines == 0 {
            return None;
        }
        // Premultiplied BGRA -> straight RGBA.
        for p in pixels.chunks_exact_mut(4) {
            let a = p[3] as u32;
            let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a / 2) / a).min(255) as u8 };
            let (b, g, r) = (un(p[0]), un(p[1]), un(p[2]));
            p[0] = r;
            p[1] = g;
            p[2] = b;
        }
        let mut img = image::RgbaImage::from_raw(w as u32, h as u32, pixels)?;
        // BIGGERSIZEOK may hand back a larger frame: brought down to the exact size with a sharp filter.
        if img.width() != px as u32 || img.height() != px as u32 {
            img = image::imageops::resize(&img, px as u32, px as u32, image::imageops::FilterType::Lanczos3);
        }
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        Some(png)
    }
}

/// `%APPDATA%\lucent\icon_cache\<fnv64(key + mtime)>.png`: launcher icons survive restarts. A file
/// key includes its modification time, so a reinstalled app's new icon is picked up.
fn disk_icon_path(cache_key: &str, key: &str) -> Option<PathBuf> {
    let mtime = std::fs::metadata(key)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in cache_key.to_ascii_lowercase().bytes().chain(mtime.to_le_bytes()) {
        hash = (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
    }
    let dir = crate::storage::db::data_dir().join("icon_cache");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(format!("{hash:016x}.png")))
}

/// Data URL for an icon key (file path, or `hwnd:<n>`) at the old default size (64 px).
pub fn icon_data_url(key: &str) -> Option<String> {
    icon_data_url_at(key, 64)
}

/// Data URL for an icon key at `px` device pixels (the bar asks for its icon size × the screen's scale), served from
/// the bounded LRU cache.
pub fn icon_data_url_at(key: &str, px: u32) -> Option<String> {
    let px = px.clamp(16, 256) as i32;
    let cache_key = format!("{key}@{px}");
    if let Some(hit) = ICON_CACHE.lock().get(&cache_key) {
        return Some(hit);
    }
    let png = if let Some(raw) = key.strip_prefix("hwnd:") {
        raw.parse::<i64>().ok().and_then(|h| {
            // Window icons are owned by the window; never destroy them.
            window_icon(HWND(h as isize as *mut core::ffi::c_void)).and_then(hicon_to_png)
        })
    } else if let Some(bytes) = disk_icon_path(&cache_key, key).and_then(|p| std::fs::read(p).ok()) {
        Some(bytes)
    } else {
        let path = key.to_string();
        let png = with_com(move || {
            let packaged = path.starts_with(super::app_search::APPS_FOLDER_PREFIX);
            if packaged || path.to_ascii_lowercase().ends_with(".exe") {
                if let Some(png) = shell_image_png(&path, px) {
                    return Some(png);
                }
            }
            if is_shortcut(&path) {
                if let Some(png) = shortcut_png(&path, px) {
                    return Some(png);
                }
            }
            let icon = if packaged {
                shell_item_icon(&path)
            } else if is_shortcut(&path) {
                shortcut_target_icon(&path).or_else(|| file_icon(&path))
            } else {
                file_icon(&path)
            };
            icon.and_then(|icon| {
                let png = hicon_to_png(icon);
                unsafe {
                    let _ = DestroyIcon(icon);
                }
                png
            })
        })
        .flatten();
        if let (Some(bytes), Some(file)) = (&png, disk_icon_path(&cache_key, key)) {
            let _ = std::fs::write(file, bytes);
        }
        png
    };
    let url = png.map(|bytes| format!("data:image/png;base64,{}", STANDARD.encode(bytes)))?;
    ICON_CACHE.lock().insert(cache_key, url.clone());
    Some(url)
}

// ---------------------------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------------------------

/// Pointer down on a dock icon: when the click will minimize (the window is the foreground one),
/// the genie snapshot starts now instead of on release.
pub fn genie_prepare(hwnd_raw: i64) {
    let hwnd = HWND(hwnd_raw as isize as *mut core::ffi::c_void);
    if sentinel::last_external_foreground() == hwnd.0 as isize && unsafe { !IsIconic(hwnd).as_bool() } {
        super::genie::prepare(hwnd);
    }
}

/// Taskbar semantics: focused -> minimize, minimized -> restore + focus, background -> focus.
/// With `icon` (the dock icon's screen rect), minimize / restore run the genie animation.
pub fn activate_window(hwnd_raw: i64, icon: Option<[i32; 4]>) -> Result<(), String> {
    use windows::Win32::Foundation::RECT;
    let hwnd = HWND(hwnd_raw as isize as *mut core::ffi::c_void);
    let icon = icon.map(|[left, top, right, bottom]| RECT { left, top, right, bottom }).filter(|r| r.right > r.left && r.bottom > r.top);
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return Err("window no longer exists".into());
        }
        let last_external = sentinel::last_external_foreground();
        if IsIconic(hwnd).as_bool() {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            match icon {
                Some(r) => super::genie::restore(hwnd, r, focus),
                None => {
                    super::genie::restore_window(hwnd);
                    focus(hwnd);
                }
            }
        } else if last_external == hwnd.0 as isize {
            match icon {
                Some(r) => super::genie::minimize(hwnd, r),
                None => super::genie::minimize_window(hwnd),
            }
        } else {
            focus(hwnd);
        }
    }
    Ok(())
}

/// Bring `hwnd` forward and make sure it really has the keyboard (2026-12-09: a restored app could come back on screen
/// while another window kept focus, so the next keystroke went to the wrong place). Windows refuses
/// SetForegroundWindow to a process that is not the foreground one, which a genie restore (focus after the animation,
/// from a worker thread) often is not: then this thread borrows the foreground thread's input state for the call,
/// and the Alt+Tab path is the last resort.
pub fn focus(hwnd: HWND) {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GetForegroundWindow};
    unsafe {
        if SetForegroundWindow(hwnd).as_bool() && GetForegroundWindow() == hwnd {
            return;
        }
        let fg = GetForegroundWindow();
        let fg_thread = if fg.is_invalid() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let me = GetCurrentThreadId();
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let ok = SetForegroundWindow(hwnd).as_bool();
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
        if !ok || GetForegroundWindow() != hwnd {
            SwitchToThisWindow(hwnd, true);
        }
    }
}

/// Launcher / pinned-app click. Order: an existing window of the same executable is restored and
/// focused (single-instance apps: Task Manager, Discord, Steam…); a packaged app is activated by
/// AUMID; anything else goes through `ShellExecuteExW`, which runs `.lnk` targets and shows the UAC
/// prompt for elevated binaries (`taskmgr.exe`) instead of failing with ERROR_ELEVATION_REQUIRED.
/// `target` must already be validated by the caller (`commands::launch_app`).
pub fn launch(target: &str) -> Result<(), String> {
    let target = target.to_string();
    on_launch_thread(move || launch_on_sta(&target))
}

/// The switch that makes a running browser open a new window instead of focusing its last one: `--new-window` for the
/// Chromium family, `-new-window` for the Firefox family. None for any other app.
pub fn new_window_flag(exe: &str) -> Option<&'static str> {
    let name = Path::new(exe).file_name()?.to_str()?.to_ascii_lowercase();
    match name.as_str() {
        "chrome.exe" | "msedge.exe" | "brave.exe" | "opera.exe" | "vivaldi.exe" | "arc.exe" | "chromium.exe" | "thorium.exe" | "yandex.exe" => Some("--new-window"),
        "firefox.exe" | "librewolf.exe" | "waterfox.exe" | "floorp.exe" | "zen.exe" => Some("-new-window"),
        _ => None,
    }
}

/// « Nouvelle fenêtre » on a running app: never surfaces the open window (`launch` does). A browser gets its new-window
/// switch, after the arguments of its pinned shortcut (the profile it opens); any other app is started again, and a
/// single-instance one shows its own window through its usual hand-off. `target` is validated by the caller.
pub fn launch_new_window(target: &str) -> Result<(), String> {
    let target = target.to_string();
    on_launch_thread(move || {
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        if let Some(aumid) = target.strip_prefix(super::app_search::APPS_FOLDER_PREFIX) {
            if let Some(exe) = known_folder_exe(aumid) {
                return shell_open(&exe, new_window_flag(&exe));
            }
            return activate_packaged(aumid).map(drop).or_else(|_| shell_open("explorer.exe", Some(&target)));
        }
        if is_shortcut(&target) {
            if let Some((exe, args)) = shortcut_target_and_args(Path::new(&target)) {
                if let Some(flag) = new_window_flag(&exe) {
                    return shell_open(&exe, Some(&with_flag(&args, flag)));
                }
            }
            return shell_open(&target, None);
        }
        shell_open(&target, new_window_flag(&target))
    })
}

/// A shortcut's own arguments, then the new-window switch (once).
fn with_flag(args: &str, flag: &str) -> String {
    let args = args.trim();
    if args.split_whitespace().any(|a| a == flag) {
        args.to_string()
    } else if args.is_empty() {
        flag.to_string()
    } else {
        format!("{args} {flag}")
    }
}

/// « Exécuter en tant qu'administrateur »: the `runas` verb (Windows shows its UAC prompt). `.exe` / `.lnk` targets,
/// and Start entries of desktop apps (run through their executable); Store apps and web apps cannot be elevated.
/// `target` is validated by the caller.
pub fn launch_elevated(target: &str) -> Result<(), String> {
    let target = target.to_string();
    on_launch_thread(move || {
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        let file = if target.starts_with(super::app_search::APPS_FOLDER_PREFIX) {
            desktop_exe(&target).ok_or("Store apps cannot run as administrator")?
        } else {
            target
        };
        shell_exec("runas", &file, None, SW_SHOWNORMAL)
    })
}

/// Runs an app's uninstaller (`uninstall::uninstall`), elevated for a machine-wide install. Brought to the
/// front like any launch: the dock never activates, so its prompts would otherwise open behind the user's app.
pub fn run_uninstaller(file: String, args: String, elevate: bool) -> Result<(), String> {
    on_launch_thread(move || {
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        shell_exec(if elevate { "runas" } else { "open" }, &file, (!args.is_empty()).then_some(args.as_str()), SW_SHOWNORMAL)
    })
}

/// PKEY_Link_TargetParsingPath: the file a Start entry runs.
const PKEY_LINK_TARGET_PARSING_PATH: windows::Win32::Foundation::PROPERTYKEY =
    windows::Win32::Foundation::PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), pid: 2 };

/// The desktop executable behind a launch target: a `.lnk`'s target, an `.exe`, or the program a Start entry
/// (`shell:AppsFolder\Chrome`) runs. None for Store apps (WindowsApps) and web apps. Needs COM on this thread.
fn desktop_exe(target: &str) -> Option<String> {
    let Some(aumid) = target.strip_prefix(super::app_search::APPS_FOLDER_PREFIX) else {
        return if is_shortcut(target) {
            resolve_shortcut(Path::new(target))
        } else {
            target.to_ascii_lowercase().ends_with(".exe").then(|| target.to_string())
        };
    };
    if aumid.contains("_crx_") || aumid.contains('!') {
        return None;
    }
    known_folder_exe(aumid).or_else(|| {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
        let wpath = wide(target);
        let exe = unsafe {
            let item: IShellItem2 = SHCreateItemFromParsingName(PCWSTR(wpath.as_ptr()), None).ok()?;
            let text = item.GetString(&PKEY_LINK_TARGET_PARSING_PATH).ok()?;
            let s = text.to_string().ok();
            CoTaskMemFree(Some(text.0 as *const core::ffi::c_void));
            s?
        };
        let lower = exe.to_ascii_lowercase();
        (lower.ends_with(".exe") && !lower.contains(r"\windowsapps\") && Path::new(&exe).exists()).then_some(exe)
    })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BrowserProfile {
    /// Folder under the browser's « User Data » (`Default`, `Profile 1`…), passed as `--profile-directory`.
    pub dir: String,
    pub name: String,
}

/// « User Data » folder of a Chromium browser, which lists its profiles. None for any other app.
fn browser_user_data(exe: &str) -> Option<PathBuf> {
    let lower = exe.to_ascii_lowercase();
    let rel = match Path::new(&lower).file_name()?.to_str()? {
        "chrome.exe" if lower.contains("chrome sxs") => r"Google\Chrome SxS\User Data",
        "chrome.exe" if lower.contains("chrome beta") => r"Google\Chrome Beta\User Data",
        "chrome.exe" => r"Google\Chrome\User Data",
        "msedge.exe" => r"Microsoft\Edge\User Data",
        "brave.exe" => r"BraveSoftware\Brave-Browser\User Data",
        _ => return None,
    };
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(rel))
}

/// Profiles from the browser's `Local State` (`profile.info_cache`), sorted by name.
fn parse_profiles(local_state: &str) -> Vec<BrowserProfile> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(local_state) else { return Vec::new() };
    let Some(cache) = json.pointer("/profile/info_cache").and_then(|c| c.as_object()) else { return Vec::new() };
    let mut out: Vec<BrowserProfile> = cache
        .iter()
        // The folder goes into a quoted command-line argument.
        .filter(|(dir, _)| !dir.is_empty() && !dir.contains('"'))
        .map(|(dir, info)| BrowserProfile {
            dir: dir.clone(),
            name: info.get("name").and_then(|n| n.as_str()).filter(|n| !n.trim().is_empty()).unwrap_or(dir).to_string(),
        })
        .collect();
    out.sort_by_key(|p| p.name.to_lowercase());
    out
}

/// A folder name no profile uses yet: the browser creates the profile on its first launch with it.
fn next_profile_dir(user_data: &Path) -> String {
    (1..).map(|n| format!("Profile {n}")).find(|d| !user_data.join(d).exists()).unwrap_or_default()
}

/// The profiles of the browser behind `target` (empty for any other app). `target` is validated by the caller.
pub fn browser_profiles(target: &str) -> Vec<BrowserProfile> {
    let target = target.to_string();
    let Some(Some(exe)) = with_com(move || desktop_exe(&target)) else { return Vec::new() };
    browser_user_data(&exe)
        .and_then(|d| std::fs::read_to_string(d.join("Local State")).ok())
        .map(|s| parse_profiles(&s))
        .unwrap_or_default()
}

/// Opens a window of the browser behind `target` in one of its profiles, or in a new profile when `profile` is None
/// (the browser then asks which account to sign in with). `target` is validated by the caller.
pub fn launch_browser_profile(target: &str, profile: Option<String>) -> Result<(), String> {
    let target = target.to_string();
    on_launch_thread(move || {
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        let exe = desktop_exe(&target).ok_or("this app has no executable")?;
        let data = browser_user_data(&exe).ok_or("this app has no browser profiles")?;
        let dir = match profile {
            Some(dir) => {
                let local = std::fs::read_to_string(data.join("Local State")).unwrap_or_default();
                parse_profiles(&local).into_iter().find(|p| p.dir == dir).ok_or("this profile no longer exists")?.dir
            }
            None => next_profile_dir(&data),
        };
        shell_open(&exe, Some(&format!("--profile-directory=\"{dir}\" --new-window")))
    })
}

/// Files dropped on a dock icon: open them with that app (macOS dock semantics). `target` and
/// `files` must already be validated by the caller (`commands::open_files_with`). Never surfaces an
/// existing window instead: single-instance apps get the paths through their own relaunch hand-off.
pub fn open_files_with(target: &str, files: Vec<String>) -> Result<(), String> {
    let target = target.to_string();
    on_launch_thread(move || {
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        if let Some(aumid) = target.strip_prefix(super::app_search::APPS_FOLDER_PREFIX) {
            if let Some(exe) = known_folder_exe(aumid) {
                return shell_open(&exe, Some(&quote_args(&files)));
            }
            return files.iter().try_for_each(|f| activate_packaged_for_file(aumid, f).map(drop).map_err(|e| format!("ActivateForFile failed ({e})")));
        }
        let exe = if is_shortcut(&target) { resolve_shortcut(Path::new(&target)).ok_or("shortcut has no target")? } else { target.clone() };
        shell_open(&exe, Some(&quote_args(&files)))
    })
}

/// Paths are validated (existing, local) so they never contain `"`; quoting keeps spaces intact.
fn quote_args(files: &[String]) -> String {
    files.iter().map(|f| format!("\"{f}\"")).collect::<Vec<_>>().join(" ")
}

fn activate_packaged_for_file(aumid: &str, file: &str) -> windows::core::Result<u32> {
    use windows::Win32::System::Com::CLSCTX_LOCAL_SERVER;
    use windows::Win32::UI::Shell::{
        ApplicationActivationManager, IApplicationActivationManager, IShellItem, SHCreateItemFromParsingName,
        SHCreateShellItemArrayFromShellItem,
    };
    let id = wide(aumid);
    let path = wide(file);
    let verb = wide("open");
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)?;
        let items: windows::Win32::UI::Shell::IShellItemArray = SHCreateShellItemArrayFromShellItem(&item)?;
        let manager: IApplicationActivationManager = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
        manager.ActivateForFile(PCWSTR(id.as_ptr()), &items, PCWSTR(verb.as_ptr()))
    }
}

fn on_launch_thread(job: impl FnOnce() -> Result<(), String> + Send + 'static) -> Result<(), String> {
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};
    let (tx, rx) = sync_channel(1);
    // Own STA thread: ShellExecute wants an STA, and a UAC prompt can hold the call for as long as
    // the user takes (the shared shell STA would time out and block icon extraction meanwhile).
    std::thread::Builder::new()
        .name("lucent-launch".into())
        .spawn(move || {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let out = job();
            if hr.is_ok() {
                unsafe { CoUninitialize() };
            }
            let _ = tx.send(out);
        })
        .map_err(|e| e.to_string())?;
    // A hung shell verb or a broken Store activation never holds the caller: after the timeout the
    // thread is left to finish (or wait on a UAC prompt) on its own and cleans up after itself.
    match rx.recv_timeout(LAUNCH_TIMEOUT) {
        Ok(out) => out,
        Err(RecvTimeoutError::Timeout) => Err("The app did not answer within 3 s (it may still open).".into()),
        Err(RecvTimeoutError::Disconnected) => Err("launch thread panicked".into()),
    }
}

const LAUNCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

fn launch_on_sta(target: &str) -> Result<(), String> {
    // The click on the dock was the last input, so this process may set the foreground: pass that
    // right on. The dock is never activated, and a consent prompt or window requested from the
    // background only flashes a button on the (hidden) taskbar: the "nothing happens" launch bug.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    if let Some(aumid) = target.strip_prefix(super::app_search::APPS_FOLDER_PREFIX) {
        // Desktop apps listed by path (`{FOLDERID}\Taskmgr.exe`) are plain executables.
        if let Some(exe) = known_folder_exe(aumid) {
            return if surface_existing(&exe) { Ok(()) } else { shell_open(&exe, None) };
        }
        if activate_packaged(aumid).is_ok() {
            return Ok(());
        }
        return shell_open("explorer.exe", Some(target));
    }
    let exe = if is_shortcut(target) {
        resolve_shortcut(Path::new(target))
    } else if target.to_ascii_lowercase().ends_with(".exe") {
        Some(target.to_string())
    } else {
        None
    };
    if exe.as_deref().is_some_and(surface_existing) {
        return Ok(());
    }
    shell_open(target, None)
}

/// `{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\Taskmgr.exe` -> `C:\Windows\System32\Taskmgr.exe`.
fn known_folder_exe(aumid: &str) -> Option<String> {
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    let (guid, rest) = aumid.strip_prefix('{')?.split_once("}\\")?;
    let id = windows::core::GUID::try_from(guid).ok()?;
    let base = unsafe {
        let p = SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s?
    };
    let exe = Path::new(&base).join(rest);
    let is_exe = exe.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe"));
    (is_exe && exe.exists()).then(|| exe.to_string_lossy().into_owned())
}

/// MSIX / Store app by AUMID (also brings a running instance to the front).
fn activate_packaged(aumid: &str) -> windows::core::Result<u32> {
    use windows::Win32::System::Com::CLSCTX_LOCAL_SERVER;
    use windows::Win32::UI::Shell::{AO_NONE, ApplicationActivationManager, IApplicationActivationManager};
    let id = wide(aumid);
    unsafe {
        let manager: IApplicationActivationManager = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
        manager.ActivateApplication(PCWSTR(id.as_ptr()), PCWSTR::null(), AO_NONE)
    }
}

/// Restore + focus a visible top-level window whose process is `exe`. False when there is none, or
/// when Windows refused to restore it (an elevated window): the caller then relaunches, and the
/// app's own single-instance logic surfaces it.
fn surface_existing(exe: &str) -> bool {
    // Every folder window is explorer.exe: "open File Explorer" must not just focus one of them.
    if Path::new(exe).file_name().is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe")) {
        return false;
    }
    // A web app's window is not its browser's: opening the browser must not just focus the PWA.
    let Some(window) = enumerate_windows().into_iter().find(|w| w.app_id.is_none() && w.exe.eq_ignore_ascii_case(exe)) else {
        return false;
    };
    unsafe {
        if IsIconic(window.hwnd).as_bool() {
            let _ = ShowWindow(window.hwnd, SW_RESTORE);
            if IsIconic(window.hwnd).as_bool() {
                return false;
            }
        }
    }
    focus(window.hwnd);
    true
}

pub fn shell_open(target: &str, args: Option<&str>) -> Result<(), String> {
    shell_exec("open", target, args, SW_SHOWNORMAL)
}

/// Win+X style launch on its own STA thread (same reasons as `launch`): `verb` is "open" or
/// "runas" (UAC prompt), `show` is SW_HIDE for console tools such as shutdown.exe.
pub fn shell_exec_sta(verb: &'static str, target: &'static str, args: Option<&'static str>, show: SHOW_WINDOW_CMD) -> Result<(), String> {
    std::thread::Builder::new()
        .name("lucent-winx".into())
        .spawn(move || {
            unsafe {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
            }
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let out = shell_exec(verb, target, args, show);
            if hr.is_ok() {
                unsafe { CoUninitialize() };
            }
            out
        })
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "launch thread panicked".to_string())?
}

/// Folder of an absolute `.exe` path (None for bare names such as `explorer.exe`, URLs, shortcuts).
pub fn working_dir(target: &str) -> Option<String> {
    let path = Path::new(target);
    let exe = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if !exe || !path.is_absolute() {
        return None;
    }
    path.parent().filter(|p| !p.as_os_str().is_empty()).map(|p| p.to_string_lossy().into_owned())
}

fn shell_exec(verb: &str, target: &str, args: Option<&str>, show: SHOW_WINDOW_CMD) -> Result<(), String> {
    let wverb = wide(verb);
    let wtarget = wide(target);
    let wargs = args.map(wide);
    // Start in the program's own folder, like Explorer does: apps such as G-Helper only open their window when
    // started from there (otherwise they assume an autostart and stay in the tray). `.lnk` keep their own folder.
    let wdir = working_dir(target).map(|d| wide(&d));
    // FLAG_NO_UI: a missing target returns an error instead of a modal "Windows cannot find…" box that
    // stays hidden behind the (hidden) taskbar and pins this thread. The UAC prompt still shows.
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(wverb.as_ptr()),
        lpFile: PCWSTR(wtarget.as_ptr()),
        lpParameters: wargs.as_ref().map(|a| PCWSTR(a.as_ptr())).unwrap_or(PCWSTR::null()),
        lpDirectory: wdir.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null()),
        nShow: show.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| format!("ShellExecuteExW failed ({e})"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_icon_shows_the_apps_real_name_and_keeps_a_chosen_one() {
        assert_eq!(shown_name("Olk", "Olk", Some("Outlook"), None), "Outlook");
        assert_eq!(shown_name("", "Olk", Some("Outlook"), None), "Outlook");
        assert_eq!(shown_name("WINWORD", "WINWORD", None, Some("Microsoft Word")), "Microsoft Word");
        assert_eq!(shown_name("", "Chrome", None, Some("Google Chrome")), "Google Chrome");
        // A name he or a shortcut chose stays.
        assert_eq!(shown_name("Mail", "Olk", Some("Outlook"), None), "Mail");
        // A sentence or nothing: the file name.
        assert_eq!(shown_name("", "Notepad++", None, Some("Notepad++ : a free (GNU) source code editor")), "Notepad++");
        assert_eq!(shown_name("Foo", "Foo", None, Some("  ")), "Foo");
        assert_eq!(shown_name("", "Foo", None, None), "Foo");
    }

    #[test]
    fn claude_windows_are_recognised() {
        assert!(claude_window("claude.exe", "Claude"));
        assert!(claude_window("vivaldi.exe", "Herzbar fork - Claude - Vivaldi"));
        assert!(claude_window("WindowsTerminal.exe", "✳ Keyboard tile fix"));
        assert!(!claude_window("vivaldi.exe", "Inbox - Outlook"));
        assert!(!claude_window("Weixin.exe", "Claude"));
        assert_eq!(claude_session_of("claude.exe", "Claude"), Some(None));
        assert_eq!(claude_session_of("claude.exe", "Herzbar fork with widgets and design"), Some(Some("Herzbar fork with widgets and design".into())));
        assert_eq!(claude_session_of("vivaldi.exe", "Claude - Vivaldi"), Some(None));
        assert_eq!(claude_session_of("Weixin.exe", "Claude"), None);
    }

    use super::*;

    #[test]
    fn a_sidebar_entry_names_the_session_exactly_or_by_a_long_prefix() {
        assert_eq!(session_name_score("Lucent fork with widgets and design", "lucent fork with  widgets and design"), 100);
        assert_eq!(session_name_score("Lucent fork with widgets…", "Lucent fork with widgets and design"), 60);
        assert_eq!(session_name_score("Lucent", "Lucent fork with widgets and design"), 0, "too short to be a prefix match");
        assert_eq!(session_name_score("Installation message", "Lucent fork with widgets and design"), 0);
        assert_eq!(session_name_score("", "x"), 0);
    }

    #[test]
    fn programs_start_in_their_own_folder() {
        assert_eq!(working_dir(r"C:\Tools\GHelper\GHelper.exe").as_deref(), Some(r"C:\Tools\GHelper"));
        assert_eq!(working_dir(r"C:\Tools\App.EXE").as_deref(), Some(r"C:\Tools"));
        assert_eq!(working_dir("explorer.exe"), None);
        assert_eq!(working_dir(r"C:\Users\me\Desktop\Steam.lnk"), None);
        assert_eq!(working_dir("ms-settings:network-wifi"), None);
    }

    #[test]
    fn browsers_open_a_new_window_with_their_own_switch() {
        assert_eq!(new_window_flag(r"C:\Program Files\Google\Chrome\Application\chrome.exe"), Some("--new-window"));
        assert_eq!(new_window_flag(r"C:\Program Files (x86)\Microsoft\Edge\Application\MSEDGE.EXE"), Some("--new-window"));
        assert_eq!(new_window_flag(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"), Some("--new-window"));
        assert_eq!(new_window_flag(r"C:\Program Files\Mozilla Firefox\firefox.exe"), Some("-new-window"));
        assert_eq!(new_window_flag(r"C:\Windows\notepad.exe"), None);
        assert_eq!(with_flag(r#"--profile-directory="Profile 1""#, "--new-window"), r#"--profile-directory="Profile 1" --new-window"#);
        assert_eq!(with_flag("  ", "--new-window"), "--new-window");
        assert_eq!(with_flag("--new-window", "--new-window"), "--new-window");
    }

    #[test]
    fn browser_profiles_come_from_local_state_and_a_new_one_takes_a_free_folder() {
        let state = r#"{"profile":{"info_cache":{
            "Profile 2":{"name":"Travail"},"Default":{"name":"Votre Chrome"},"Profile 3":{"name":"  "},"Bad\"dir":{"name":"x"}}}}"#;
        let dirs: Vec<(String, String)> = parse_profiles(state).into_iter().map(|p| (p.dir, p.name)).collect();
        assert_eq!(dirs, [("Profile 3".into(), "Profile 3".into()), ("Profile 2".into(), "Travail".into()), ("Default".into(), "Votre Chrome".into())]);
        assert!(parse_profiles("not json").is_empty());
        assert!(parse_profiles("{}").is_empty());

        let data = std::env::temp_dir().join(format!("lucent-profiles-{}", std::process::id()));
        std::fs::create_dir_all(data.join("Profile 1")).unwrap();
        assert_eq!(next_profile_dir(&data), "Profile 2");
        let _ = std::fs::remove_dir_all(&data);

        assert!(browser_user_data(r"C:\Program Files\Google\Chrome\Application\chrome.exe").unwrap().ends_with(r"Google\Chrome\User Data"));
        assert!(browser_user_data(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe").unwrap().ends_with(r"Microsoft\Edge\User Data"));
        assert!(browser_user_data(r"C:\Windows\notepad.exe").is_none());
    }

    #[test]
    fn path_style_aumids_resolve_to_their_exe() {
        // FOLDERID_System, as the AppsFolder lists Task Manager.
        let exe = known_folder_exe(r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\Taskmgr.exe").expect("taskmgr resolves");
        assert!(exe.to_ascii_lowercase().ends_with(r"\system32\taskmgr.exe"), "{exe}");
        assert_eq!(known_folder_exe("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), None);
        assert_eq!(known_folder_exe(r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\drivers"), None);
    }
}

#[cfg(test)]
mod aumid_tests {
    use super::{RawWindow, own_app_id, pin_claims};
    use windows::Win32::Foundation::HWND;

    #[test]
    fn web_apps_get_their_own_entry() {
        // A browser's own windows carry no marker: they stay with the browser.
        assert_eq!(own_app_id(Some("Chrome".into()), None), None);
        assert_eq!(own_app_id(Some("MSEdge.UserData.Profile1".into()), None), None);
        assert_eq!(own_app_id(None, None), None);
        // Web apps installed from the browser or from the Store.
        assert_eq!(own_app_id(Some("Chrome._crx_abcdef".into()), None).as_deref(), Some("Chrome._crx_abcdef"));
        let tiktok_id = "BytedancePte.Ltd.TikTok_6yccndn6064se!App";
        assert_eq!(own_app_id(Some(tiktok_id.into()), None).as_deref(), Some(tiktok_id));
        // A Store app's window carries its own process's AUMID: nothing to split off.
        let calc_id = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        assert_eq!(own_app_id(Some(calc_id.into()), Some(&calc_id.to_ascii_lowercase())), None);

        let edge = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe";
        let window = |exe: &str, aumid: Option<&str>, app_id: Option<&str>| RawWindow {
            hwnd: HWND::default(),
            title: String::new(),
            exe: exe.into(),
            aumid: aumid.map(Into::into),
            app_id: app_id.map(Into::into),
        };
        let tiktok = window(edge, None, Some(tiktok_id));
        assert!(!pin_claims(Some(edge), None, &tiktok), "the Edge pin must not take the web app");
        assert!(pin_claims(None, Some(&tiktok_id.to_ascii_lowercase()), &tiktok));
        assert!(pin_claims(Some(&edge.to_ascii_uppercase()), None, &window(edge, None, None)));
        assert!(!pin_claims(None, Some(tiktok_id), &window(edge, None, None)));
        let calc = window(r"C:\Program Files\WindowsApps\Calc\CalculatorApp.exe", Some(calc_id), None);
        assert!(pin_claims(None, Some(calc_id), &calc), "a Store pin takes its app's windows");
    }

    /// Hand check: open a browser and an installed web app first. `cargo test --lib live_window_aumids -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_window_aumids() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        for w in super::enumerate_windows() {
            let exe = w.exe.rsplit('\\').next().unwrap_or("");
            println!("{exe:<26} own={:<44} window={:?}", format!("{:?}", w.app_id), super::window_aumid(w.hwnd));
        }
    }

    /// Hand check: open Calculator / Photos first. `cargo test --lib live_packaged_aumid -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_packaged_aumid() {
        let wins = super::enumerate_windows();
        for w in &wins {
            println!("{:<40} {:?}", w.exe.rsplit('\\').next().unwrap_or(""), w.aumid);
        }
        assert!(wins.iter().any(|w| w.aumid.is_some()), "no packaged window open");
    }

    #[test]
    fn desktop_process_has_no_aumid() {
        assert_eq!(super::process_aumid(std::process::id()), None);
    }
}
