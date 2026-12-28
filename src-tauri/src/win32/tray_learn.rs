//! The way to any app's own tray menu, new apps included (build 227; Richard, 2026-12-22: « why cant u just expose
//! those menus and make it how windows does it … if i have new apps it would not work then »).
//!
//! An app tells Windows with `Shell_NotifyIcon` which window, message and icon id its tray icon has; nothing public
//! hands that out later. The call reaches the first window of class `Shell_TrayWnd` as WM_COPYDATA. So on the first right
//! click on an app `tray_icons::tray_host` does not know, a hidden window of that class stands in front of Explorer's
//! for a second or two, passes everything on, and asks that one app to register again (« TaskbarCreated », which
//! Windows itself also sends when the main display's scale changes). What it said is remembered per app. While
//! `tray_live` listens for icon changes (build 236) its window is that one, and no second is opened. No process is opened or read, tooltips are skipped, and it never starts while a game or a fullscreen
//! app is open (Richard's condition, because of anti-cheat).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{APPBARDATA, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHAppBarMessage, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, w};

use super::{apps_enum, from_wide, taskbar};

/// How long an app gets to register again.
const LONGEST: Duration = Duration::from_millis(2000);
/// After its icon was heard: the version call follows at once.
const SETTLE: Duration = Duration::from_millis(300);

const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_SETVERSION: u32 = 4;

/// What an app's tray icon answers to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Learned {
    class: String,
    uid: u32,
    callback: u32,
    /// `NOTIFYICON_VERSION_4` packs its messages differently; None: the app never said.
    pub version: Option<u32>,
}

/// Pure: what Explorer posts for one right click on such an icon, the cursor at `x`, `y`.
pub fn right_click(l: &Learned, version: u32, x: i32, y: i32) -> Vec<(u32, usize, isize)> {
    let events: &[u32] = if version >= 3 { &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU] } else { &[WM_RBUTTONDOWN, WM_RBUTTONUP] };
    events
        .iter()
        .map(|&e| {
            if version >= 4 {
                (l.callback, ((y as u16 as usize) << 16) | x as u16 as usize, (((l.uid & 0xffff) << 16) | e) as i32 as isize)
            } else {
                (l.callback, l.uid as usize, e as isize)
            }
        })
        .collect()
}

/// The versions to try, in order.
pub fn versions(l: &Learned) -> Vec<u32> {
    l.version.map_or(vec![0, 4], |v| vec![v])
}

// ---------------------------------------------------------------------------------------------
// Remembered apps
// ---------------------------------------------------------------------------------------------

fn file() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(crate::storage::db::APP_DIR).join("tray_menus.json"))
}

static KNOWN: Lazy<Mutex<HashMap<String, Learned>>> =
    Lazy::new(|| Mutex::new(file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()));
/// The exact window, for as long as it lives: class names are not always unique.
static LIVE: Lazy<Mutex<HashMap<String, isize>>> = Lazy::new(|| Mutex::new(HashMap::new()));
/// Processes that were asked once already: an app that does not answer is not asked on every click.
static ASKED: Lazy<Mutex<HashSet<u32>>> = Lazy::new(|| Mutex::new(HashSet::new()));

/// Learned but not yet seen to open a menu: used again on the next click, never written to the file.
static UNSURE: Lazy<Mutex<HashMap<String, Learned>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn keep(key: &str, hwnd: HWND, learned: Learned) {
    LIVE.lock().insert(key.to_string(), hwnd.0 as isize);
    UNSURE.lock().insert(key.to_string(), learned);
}

pub fn remember(key: &str, hwnd: HWND, learned: Learned) {
    UNSURE.lock().remove(key);
    LIVE.lock().insert(key.to_string(), hwnd.0 as isize);
    let mut known = KNOWN.lock();
    if known.get(key) == Some(&learned) || (known.len() >= 200 && !known.contains_key(key)) {
        return;
    }
    known.insert(key.to_string(), learned);
    if let (Some(f), Ok(json)) = (file(), serde_json::to_string(&*known)) {
        let _ = std::fs::write(f, json);
    }
}

/// The icon window of a remembered app. After a restart of the app its class finds it, when exactly one window has it;
/// otherwise the app is asked again.
pub fn known(key: &str, pids: &HashSet<u32>) -> Option<(HWND, Learned)> {
    let sure = KNOWN.lock().get(key).cloned();
    let learned = sure.or_else(|| UNSURE.lock().get(key).cloned())?;
    let fits = |h: HWND| pids.contains(&apps_enum::window_pid(h)) && class_of(h) == learned.class;
    if let Some(h) = LIVE.lock().get(key).map(|h| HWND(*h as *mut _)).filter(|h| fits(*h)) {
        return Some((h, learned));
    }
    let mut found = top_level().into_iter().chain(message_only()).filter(|h| fits(*h));
    let hwnd = found.next()?;
    found.next().is_none().then_some((hwnd, learned))
}

// ---------------------------------------------------------------------------------------------
// Never beside a game
// ---------------------------------------------------------------------------------------------

/// Pure: an anti-cheat program (`exe`: path or file name). Its own icon is never asked, and no click is posted to it.
pub fn is_anti_cheat(exe: &str) -> bool {
    const EXES: [&str; 6] = ["vgtray.exe", "vgc.exe", "easyanticheat.exe", "easyanticheat_eos.exe", "beservice.exe", "faceitclient.exe"];
    let lower = exe.to_ascii_lowercase();
    EXES.contains(&lower.rsplit('\\').next().unwrap_or("")) || lower.contains("\\riot vanguard\\")
}

/// Pure: a running game, by file name (`exe`, readable for protected games too) or folder (`path`, when readable).
fn is_game(exe: &str, path: &str) -> bool {
    const EXES: [&str; 12] = ["robloxplayerbeta.exe", "overwatch.exe", "wow.exe", "diablo iv.exe", "cod.exe", "valorant.exe", "valorant-win64-shipping.exe", "league of legends.exe", "leagueclient.exe", "easyanticheat.exe", "easyanticheat_eos.exe", "beservice.exe"];
    const FOLDERS: [&str; 8] = ["\\ea games\\", "\\origin games\\", "\\ubisoft game launcher\\games\\", "\\gog galaxy\\games\\", "\\steamapps\\common\\", "\\epic games\\", "\\xboxgames\\", "\\riot games\\"];
    const NOT: [&str; 4] = ["\\riot client\\", "\\epic games\\launcher\\", "\\epic games\\epic online services\\", "\\wallpaper_engine\\"];
    EXES.contains(&exe) || (FOLDERS.iter().any(|f| path.contains(f)) && !NOT.iter().any(|n| path.contains(n)))
}

/// The class of a visible borderless window over a whole screen, in front or not, on any screen.
fn fullscreen_window() -> Option<String> {
    let own = std::process::id();
    let covers = |h: HWND| unsafe {
        let (style, ex) = (GetWindowLongW(h, GWL_STYLE) as u32, GetWindowLongW(h, GWL_EXSTYLE) as u32);
        let overlay = WS_EX_TRANSPARENT.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0;
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || ex & overlay != 0 || style & WS_CAPTION.0 == WS_CAPTION.0 || style & WS_THICKFRAME.0 != 0 {
            return false;
        }
        let mut r = RECT::default();
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetWindowRect(h, &mut r).is_err() || !GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
            && apps_enum::window_pid(h) != own
            && !matches!(class_of(h).as_str(), "Progman" | "WorkerW" | "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow")
            && !apps_enum::is_cloaked(h)
    };
    top_level().into_iter().find(|h| covers(*h)).map(class_of)
}

/// Whether a fullscreen app is open right now.
pub(super) fn fullscreen() -> Option<String> {
    // Not known counts as busy.
    let state = unsafe { SHQueryUserNotificationState() }.unwrap_or(QUNS_BUSY);
    if [QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_PRESENTATION_MODE].contains(&state) {
        return Some("Windows says a fullscreen app is in front".into());
    }
    if let Some(class) = fullscreen_window() {
        return Some(format!("a fullscreen app is open ({class})"));
    }
    None
}

/// Whether a game is among these new processes.
pub(super) fn games_among(pids: &[u32]) -> bool {
    let paths: Vec<(u32, Option<String>)> = pids.iter().map(|p| (*p, apps_enum::process_image_path(*p))).collect();
    // A protected process hides its path, not its name.
    let names = if paths.iter().any(|(_, path)| path.is_none()) { exe_names() } else { Vec::new() };
    paths.into_iter().any(|(pid, path)| {
        let path = path.unwrap_or_default().to_ascii_lowercase();
        let exe = names.iter().find(|(p, _)| *p == pid).map_or_else(|| path.rsplit('\\').next().unwrap_or("").to_string(), |(_, n)| n.clone());
        is_game(&exe, &path)
    })
}

/// Why nothing may be asked right now.
pub(super) fn blocked() -> Option<String> {
    if let Some(why) = fullscreen() {
        return Some(why);
    }
    let procs = exe_names();
    if procs.is_empty() {
        return Some("the running apps cannot be read".into());
    }
    let game = procs.iter().find(|(pid, exe)| is_game(exe, &apps_enum::process_image_path(*pid).unwrap_or_default().to_ascii_lowercase()));
    game.map(|(_, exe)| format!("a game is running ({exe})"))
}

// ---------------------------------------------------------------------------------------------
// Standing in
// ---------------------------------------------------------------------------------------------

/// What one Shell_NotifyIcon call says about its icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Note {
    call: u32,
    hwnd: u32,
    uid: u32,
    /// Only when the call sets it (NIF_MESSAGE).
    callback: Option<u32>,
    /// Only for NIM_SETVERSION.
    version: Option<u32>,
    hidden: bool,
}

/// Pure: signature, call, then NOTIFYICONDATAW with 32-bit handles.
fn parse(data: &[u8]) -> Option<Note> {
    let at = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if at(0)? != 0x3475_3423 {
        return None;
    }
    let (call, flags) = (at(4)?, at(20)?);
    Some(Note {
        call,
        hwnd: at(12)?,
        uid: at(16)?,
        callback: if flags & 0x1 != 0 { at(24) } else { None },
        version: if call == NIM_SETVERSION { at(808) } else { None },
        // NIF_STATE, then state and mask: NIS_HIDDEN.
        hidden: flags & 0x8 != 0 && at(288)? & at(292)? & 0x1 != 0,
    })
}

/// Pure: the app's first visible icon, with the version it asked for.
fn pick(notes: &[Note]) -> Option<(u32, u32, u32, Option<u32>)> {
    let icon = notes.iter().find(|n| n.callback.is_some_and(|c| c != 0) && !n.hidden && (n.call == NIM_ADD || n.call == NIM_MODIFY))?;
    let version = notes.iter().rev().find_map(|n| n.version.filter(|_| n.hwnd == icon.hwnd && n.uid == icon.uid));
    Some((icon.hwnd, icon.uid, icon.callback?, version))
}

static REAL: AtomicIsize = AtomicIsize::new(0);
static TARGET: Lazy<Mutex<HashSet<u32>>> = Lazy::new(|| Mutex::new(HashSet::new()));
static NOTES: Mutex<Vec<Note>> = Mutex::new(Vec::new());
/// One stand-in at a time.
pub(super) static BUSY: Mutex<()> = Mutex::new(());

fn hand_on(msg: u32, w: WPARAM, l: LPARAM) -> usize {
    let mut answer = 0usize;
    if msg != WM_COPYDATA && !unsafe { InSendMessage() }.as_bool() {
        // Posted here, so nobody waits for an answer.
        let _ = unsafe { PostMessageW(Some(HWND(REAL.load(Ordering::SeqCst) as *mut _)), msg, w, l) };
        return 0;
    }
    // Not SMTO_BLOCK: Explorer may ask the sender something meanwhile. A hung Explorer never holds an app for long.
    unsafe { SendMessageTimeoutW(HWND(REAL.load(Ordering::SeqCst) as *mut _), msg, w, l, SMTO_ABORTIFHUNG, 3000, Some(&mut answer)) };
    answer
}

unsafe extern "system" fn stand_in(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA && l.0 != 0 {
        let cds = unsafe { &*(l.0 as *const COPYDATASTRUCT) };
        let data: &[u8] = if cds.dwData == 1 && !cds.lpData.is_null() { unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) } } else { &[] };
        let note = parse(data);
        let pid = note.map_or(0, |n| apps_enum::window_pid(HWND(n.hwnd as usize as *mut _)));
        let target = pid != 0 && TARGET.lock().contains(&pid);
        let answer = hand_on(msg, w, l);
        let Some(note) = note else { return LRESULT(answer as isize) };
        let again = note.call == NIM_ADD && answer == 0 && (target || super::tray_live::asked(pid));
        super::tray_live::heard(data, answer != 0 || again);
        if target {
            let mut notes = NOTES.lock();
            if notes.len() < 200 {
                notes.push(note);
            }
        }
        if again {
            // Explorer still has this icon, so it refuses the second « add », and some apps then stop before they say
            // their version. The same data as a change: accepted means the icon is there, which is what the app asked.
            let mut again = data.to_vec();
            again[4..8].copy_from_slice(&NIM_MODIFY.to_le_bytes());
            let copy = COPYDATASTRUCT { dwData: 1, cbData: cds.cbData, lpData: again.as_mut_ptr() as *mut _ };
            return LRESULT(hand_on(msg, w, LPARAM(&copy as *const _ as isize)) as isize);
        }
        return LRESULT(answer as isize);
    }
    match msg {
        WM_CLOSE => LRESULT(0),
        // Not the registered ones (0xC000 and up): those are sent to every window, so Explorer has its own copy.
        _ if msg == WM_COMMAND || (WM_USER..0xC000).contains(&msg) => LRESULT(hand_on(msg, w, l) as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

/// Ask the app (`pids`) for its icon: its window and what it answers to. Takes at most `LONGEST`.
pub fn learn(pids: &HashSet<u32>) -> Result<(HWND, Learned), String> {
    let Some(_one) = BUSY.try_lock_for(Duration::from_millis(300)) else { return Err("another app is being asked".into()) };
    if pids.iter().all(|p| ASKED.lock().contains(p)) {
        return Err("asked before".into());
    }
    if let Some(why) = blocked() {
        return Err(why);
    }
    let real = taskbar::explorer_tray().ok_or("no Explorer tray")?;
    let standing = super::tray_live::standing();
    if !standing && unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok() != Some(real) {
        return Err("another program stands in for the tray".into());
    }
    ASKED.lock().extend(pids);
    *TARGET.lock() = pids.clone();
    NOTES.lock().clear();
    let windows: Vec<isize> = top_level().into_iter().filter(|h| pids.contains(&apps_enum::window_pid(*h))).map(|h| h.0 as isize).collect();
    // Its own thread: the window and its message loop end with it, whatever happens.
    let real = real.0 as isize;
    let ran = std::thread::Builder::new().name("lucent-tray-learn".into()).spawn(move || if standing { ask_and_wait(&windows, None) } else { listen(real, &windows) }).ok().and_then(|t| t.join().ok()).unwrap_or(false);
    let picked = pick(&NOTES.lock());
    TARGET.lock().clear();
    if !ran {
        return Err("the stand-in window could not open".into());
    }
    let (hwnd, uid, callback, version) = picked.ok_or("the app did not answer")?;
    let hwnd = HWND(hwnd as usize as *mut _);
    Ok((hwnd, Learned { class: class_of(hwnd), uid, callback, version }))
}

/// This process's window in front of Explorer's, 0 = none.
static STAND_IN: AtomicIsize = AtomicIsize::new(0);
/// Held while the order of the two windows matters. The window's own thread never waits for it once the window is open:
/// whoever holds it needs that thread to answer.
static ORDER: Mutex<()> = Mutex::new(());

/// `SHAppBarMessage` for Herzbar's own calls: they go to the first `Shell_TrayWnd`, and when that is this process's
/// stand-in, what it passes on is answered as if all were well and then ignored (other programs' calls are not). So no
/// space was reserved for the dock, or only on the screen that was done before `tray_live` listened (tested on the XPS,
/// 2026-12-28). The stand-in steps behind Explorer's window for the call; what an app says of its icon meanwhile goes
/// straight to Explorer.
pub(super) fn appbar_message(message: u32, data: &mut APPBARDATA) -> usize {
    // Bounded: also called while quitting and after a crash.
    let order = ORDER.try_lock_for(Duration::from_millis(1000));
    let place = |hwnd: isize, after: HWND| unsafe { SetWindowPos(HWND(hwnd as *mut _), Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING) };
    let ours = STAND_IN.load(Ordering::SeqCst);
    if ours != 0 {
        let _ = place(ours, HWND_BOTTOM);
    }
    let answer = unsafe { SHAppBarMessage(message, data) };
    // Not when it is closing: it went behind for good.
    if ours != 0 && STAND_IN.load(Ordering::SeqCst) == ours {
        let _ = place(ours, HWND_TOPMOST);
    }
    drop(order);
    answer
}

/// The window in front of Explorer's (`real`), on the calling thread, which must pump its messages. Holds `BUSY`.
pub(super) fn open_window(real: HWND) -> Option<HWND> {
    // It opens in front: not in the middle of an `appbar_message`.
    let _order = ORDER.lock();
    REAL.store(real.0 as isize, Ordering::SeqCst);
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let class = WNDCLASSW { lpfnWndProc: Some(stand_in), hInstance: module.into(), lpszClassName: w!("Shell_TrayWnd"), ..Default::default() };
        RegisterClassW(&class);
        let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(ex, w!("Shell_TrayWnd"), None, WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None).ok()?;
        // Apps with fewer rights (sandboxed ones) reach Explorer's window, so they must reach this one too.
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
        share_taskband(hwnd, real);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        STAND_IN.store(hwnd.0 as isize, Ordering::SeqCst);
        Some(hwnd)
    }
}

/// In front again, unless an `appbar_message` has it behind just now: the next look does it then.
pub(super) fn raise(hwnd: HWND) {
    let Some(_order) = ORDER.try_lock() else { return };
    let _ = unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
}

/// Programs find the taskbar's buttons (progress, badges, thumbnail buttons) through this property of the first tray
/// window.
pub(super) fn share_taskband(hwnd: HWND, real: HWND) {
    unsafe {
        let band = GetPropW(real, w!("TaskbandHWND"));
        if !band.is_invalid() && GetPropW(hwnd, w!("TaskbandHWND")) != band {
            let _ = SetPropW(hwnd, w!("TaskbandHWND"), Some(band));
        }
    }
}

/// Answers what waits for this thread's window.
pub(super) fn serve() {
    let mut m = MSG::default();
    while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
        unsafe { DispatchMessageW(&m) };
    }
}

pub(super) fn close_window(hwnd: HWND) {
    STAND_IN.store(0, Ordering::SeqCst);
    unsafe {
        // Behind Explorer's first, so new calls go there, then those already on their way: destroying the window would
        // answer them « refused », and an app that starts right now would lose its icon.
        let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        serve();
        let _ = RemovePropW(hwnd, w!("TaskbandHWND"));
        let _ = DestroyWindow(hwnd);
        if let Ok(module) = GetModuleHandleW(None) {
            let _ = UnregisterClassW(w!("Shell_TrayWnd"), Some(module.into()));
        }
    }
}

fn listen(real: isize, ask: &[isize]) -> bool {
    let Some(hwnd) = open_window(HWND(real as *mut _)) else { return false };
    let ran = ask_and_wait(ask, Some(hwnd));
    close_window(hwnd);
    ran
}

/// Asks and waits for the answer; `own`: this thread's window, kept in front and served meanwhile.
fn ask_and_wait(ask: &[isize], own: Option<HWND>) -> bool {
    unsafe {
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        for h in ask {
            let _ = PostMessageW(Some(HWND(*h as *mut _)), created, WPARAM(0), LPARAM(0));
        }
        let start = Instant::now();
        let mut raised = Instant::now();
        let mut heard: Option<Instant> = None;
        while start.elapsed() < LONGEST && heard.is_none_or(|t| t.elapsed() < SETTLE) {
            MsgWaitForMultipleObjects(None, false, 30, QS_ALLINPUT);
            serve();
            if let Some(hwnd) = own.filter(|_| raised.elapsed() > Duration::from_millis(100)) {
                raise(hwnd);
                raised = Instant::now();
            }
            if heard.is_none() && pick(&NOTES.lock()).is_some() {
                heard = Some(Instant::now());
            }
        }
        true
    }
}

// ---------------------------------------------------------------------------------------------
// Windows and processes
// ---------------------------------------------------------------------------------------------

/// (pid, lower-case exe file name) of every process, protected ones included.
fn exe_names() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            out.push((e.th32ProcessID, from_wide(&e.szExeFile[..len]).to_ascii_lowercase()));
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

pub(super) fn top_level() -> Vec<HWND> {
    unsafe extern "system" fn cb(hwnd: HWND, l: LPARAM) -> BOOL {
        unsafe { &mut *(l.0 as *mut Vec<HWND>) }.push(hwnd);
        BOOL(1)
    }
    let mut out: Vec<HWND> = Vec::new();
    let _ = unsafe { EnumWindows(Some(cb), LPARAM(&mut out as *mut _ as isize)) };
    out
}

/// Windows that only receive messages: `EnumWindows` leaves them out.
fn message_only() -> Vec<HWND> {
    let mut out: Vec<HWND> = Vec::new();
    while let Ok(h) = unsafe { FindWindowExW(Some(HWND_MESSAGE), out.last().copied(), None, None) } {
        if h.is_invalid() || out.len() >= 5000 {
            break;
        }
        out.push(h);
    }
    out
}

fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    from_wide(&buf[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(set: &[(usize, u32)]) -> Vec<u8> {
        let mut d = vec![0u8; 968];
        for (o, v) in [(0, 0x3475_3423u32), (8, 956), (12, 0x1234), (16, 501)].iter().chain(set) {
            d[*o..*o + 4].copy_from_slice(&v.to_le_bytes());
        }
        d
    }

    #[test]
    fn an_icon_is_read_from_what_the_app_tells_windows() {
        let add = parse(&data(&[(4, 0), (20, 0x7), (24, 0x8064), (808, 9)])).unwrap();
        assert_eq!(add, Note { call: 0, hwnd: 0x1234, uid: 501, callback: Some(0x8064), version: None, hidden: false });
        let version = parse(&data(&[(4, 4), (808, 4)])).unwrap();
        assert_eq!(pick(&[add, version]), Some((0x1234, 501, 0x8064, Some(4))));
        assert_eq!(pick(&[add]), Some((0x1234, 501, 0x8064, None)));
        // A tooltip change says nothing about the message; a hidden icon has no menu to open.
        let tip = parse(&data(&[(4, 1), (20, 0x4), (24, 0x8064)])).unwrap();
        let hidden = parse(&data(&[(4, 0), (20, 0x9), (24, 0x8064), (288, 1), (292, 1)])).unwrap();
        assert_eq!(pick(&[tip, hidden]), None);
        // Another icon's version is not this one's.
        assert_eq!(pick(&[add, Note { uid: 7, ..version }]), Some((0x1234, 501, 0x8064, None)));
        assert_eq!(parse(&[1, 2, 3]), None);
        assert_eq!(parse(&data(&[(0, 5)])), None);
    }

    /// Live: with this process's stand-in open, a one-pixel band at the top of the main screen really comes off its work
    /// area, and goes back. Maximized windows there move by a pixel for a second.
    #[test]
    #[ignore]
    fn live_a_band_counts_while_the_stand_in_is_open() {
        use std::sync::atomic::AtomicBool;
        use windows::Win32::UI::Shell::{ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS};
        if let Some(why) = blocked() {
            panic!("not now: {why}");
        }
        static DONE: AtomicBool = AtomicBool::new(false);
        let _one = BUSY.lock();
        let real = taskbar::explorer_tray().expect("Explorer's tray").0 as isize;
        let (tx, rx) = std::sync::mpsc::channel();
        let window = std::thread::spawn(move || {
            let hwnd = open_window(HWND(real as *mut _));
            tx.send(hwnd.is_some()).unwrap();
            let Some(hwnd) = hwnd else { return };
            while !DONE.load(Ordering::SeqCst) {
                unsafe { MsgWaitForMultipleObjects(None, false, 30, QS_ALLINPUT) };
                serve();
            }
            close_window(hwnd);
        });
        assert!(rx.recv().unwrap(), "the stand-in opens");
        let screen = || {
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(HWND::default(), windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTOPRIMARY), &mut info) };
            info
        };
        let before = screen();
        let m = before.rcMonitor;
        let hwnd = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), None, WS_POPUP, 0, 0, 1, 1, None, None, None, None) }.unwrap();
        let mut abd = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, uCallbackMessage: WM_APP, uEdge: ABE_TOP, ..Default::default() };
        appbar_message(ABM_NEW, &mut abd);
        abd.rc = RECT { bottom: m.top + 1, ..m };
        appbar_message(ABM_QUERYPOS, &mut abd);
        appbar_message(ABM_SETPOS, &mut abd);
        std::thread::sleep(Duration::from_millis(500));
        let with = screen().rcWork;
        let front = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.map(|h| h.0 as isize).unwrap_or(0) == STAND_IN.load(Ordering::SeqCst);
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut abd) };
        std::thread::sleep(Duration::from_millis(500));
        let after = screen().rcWork;
        let _ = unsafe { DestroyWindow(hwnd) };
        DONE.store(true, Ordering::SeqCst);
        window.join().unwrap();
        println!("before {:?}, with the band {with:?}, after {after:?}, stand-in in front again {front}", before.rcWork);
        assert_eq!(with, RECT { top: m.top + 1, ..before.rcWork });
        assert_eq!(after, before.rcWork);
    }

    #[test]
    fn a_right_click_is_what_explorer_posts() {
        let l = |version| Learned { class: String::new(), uid: 501, callback: 0x8064, version };
        assert_eq!(right_click(&l(None), 0, 10, 20), [(0x8064, 501, 0x204), (0x8064, 501, 0x205)]);
        assert_eq!(right_click(&l(None), 3, 10, 20).last(), Some(&(0x8064, 501, 0x7b)));
        // Version 4: the cursor in wParam (negative on a left screen), the icon id above the event.
        assert_eq!(right_click(&l(None), 4, -5, 20).last(), Some(&(0x8064, (20 << 16) | 0xFFFB, (501 << 16) | 0x7b)));
        assert_eq!((versions(&l(None)), versions(&l(Some(3)))), (vec![0, 4], vec![3]));
    }

    #[test]
    fn games_stop_it_and_their_launchers_do_not() {
        assert!(is_game("valorant-win64-shipping.exe", ""));
        assert!(is_game("cs2.exe", r"c:\program files (x86)\steam\steamapps\common\counter-strike\cs2.exe"));
        assert!(is_game("x.exe", r"c:\riot games\valorant\live\x.exe"));
        assert!(is_game("bf6.exe", r"d:\ea games\battlefield 6\bf6.exe") && is_game("robloxplayerbeta.exe", ""));
        for (exe, path) in [("steam.exe", r"c:\program files (x86)\steam\steam.exe"), ("riotclientservices.exe", r"c:\riot games\riot client\riotclientservices.exe"), ("vgtray.exe", r"c:\program files\riot vanguard\vgtray.exe"), ("epicgameslauncher.exe", r"c:\program files (x86)\epic games\launcher\portal\epicgameslauncher.exe")] {
            assert!(!is_game(exe, path), "{exe}");
        }
    }

    #[test]
    fn anti_cheat_icons_are_left_alone() {
        for exe in [r"C:\Program Files\Riot Vanguard\vgtray.exe", "vgc.exe", r"C:\Program Files\Riot Vanguard\new-name.exe"] {
            assert!(is_anti_cheat(exe), "{exe}");
        }
        for exe in [r"C:\Riot Games\Riot Client\RiotClientServices.exe", r"C:\Program Files\Microsoft OneDrive\OneDrive.exe", ""] {
            assert!(!is_anti_cheat(exe), "{exe}");
        }
    }

    static MENU_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    const OWN: u32 = WM_APP + 77;

    fn own_icon(hwnd: HWND) {
        use windows::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIM_ADD, NIM_SETVERSION, NOTIFYICONDATAW, Shell_NotifyIconW};
        let mut n = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 77, uFlags: NIF_ICON | NIF_MESSAGE, uCallbackMessage: OWN, ..Default::default() };
        n.hIcon = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
        n.Anonymous.uVersion = 4;
        unsafe {
            // An app that stops when « add » is refused: the version is only heard when the stand-in answers as it should.
            if Shell_NotifyIconW(NIM_ADD, &n).as_bool() {
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &n);
            }
        }
    }

    unsafe extern "system" fn app_window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) } {
            own_icon(hwnd);
        } else if msg == OWN && l.0 as u32 == (77 << 16) | WM_CONTEXTMENU {
            MENU_ASKED.store(true, Ordering::SeqCst);
        }
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }

    /// The whole way with an icon of the test's own; no other app is asked anything.
    #[test]
    #[ignore = "stands in for the Windows tray for a second"]
    fn live_an_unknown_app_is_learned() {
        if std::env::var("LUCENT_LEARN_RUN").as_deref() != Ok("1") {
            println!("not started: LUCENT_LEARN_RUN is not 1");
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel::<isize>();
        std::thread::spawn(move || unsafe {
            let module = GetModuleHandleW(None).unwrap();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(app_window), hInstance: module.into(), lpszClassName: w!("HerzbarLearnTest"), ..Default::default() });
            let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("HerzbarLearnTest"), None, WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None).unwrap();
            own_icon(hwnd);
            tx.send(hwnd.0 as isize).unwrap();
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                DispatchMessageW(&m);
            }
        });
        let hwnd = HWND(rx.recv().unwrap() as *mut _);
        let start = Instant::now();
        let got = learn(&HashSet::from([std::process::id()]));
        println!("learned in {} ms: {got:?}", start.elapsed().as_millis());
        let back = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok() == taskbar::explorer_tray();
        if let Ok((h, l)) = &got {
            for (msg, w, lp) in right_click(l, l.version.unwrap_or(0), 10, 20) {
                let _ = unsafe { PostMessageW(Some(*h), msg, WPARAM(w), LPARAM(lp)) };
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        unsafe {
            use windows::Win32::UI::Shell::{NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW};
            let n = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 77, ..Default::default() };
            let _ = Shell_NotifyIconW(NIM_DELETE, &n);
        }
        assert!(back, "Explorer's tray is first again");
        assert_eq!(got, Ok((hwnd, Learned { class: "HerzbarLearnTest".into(), uid: 77, callback: OWN, version: Some(4) })));
        assert!(MENU_ASKED.load(Ordering::SeqCst), "the right click arrived");
    }
}
