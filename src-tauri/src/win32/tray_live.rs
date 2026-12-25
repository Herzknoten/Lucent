//! What a tray icon looks like right now (Richard, 2026-12-24: PowerToys Awake is gray when off, blue when on, with
//! the time left in its text, and the bar kept showing the icon of its exe).
//!
//! Windows keeps only an app's first icon in the registry and shows the live tray to nobody while the taskbar is
//! hidden. The app does say every change with `Shell_NotifyIcon`, which arrives as WM_COPYDATA at the first window of
//! class `Shell_TrayWnd`. So the hidden window `tray_learn` puts in front of Explorer's for a moment stays there here:
//! everything is passed on, and the icon and text are noted on the way. No polling of any app, no process is opened
//! beyond its file name.
//!
//! The same condition as for `tray_learn` (Richard, because of anti-cheat): never while a game or a fullscreen app is
//! open. The window goes away then (within a second) and comes back afterwards; anti-cheat programs' own icons are
//! passed on unread. It also goes the moment Explorer ends: a starting Explorer that finds a tray would not become the
//! shell.
//!
//! Every program's tray and appbar calls wait for the window's thread, so that thread only passes on, copies the icon
//! handle and looks for games; pictures are drawn on another.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use once_cell::sync::Lazy;
use parking_lot::{Condvar, Mutex};
use serde::Serialize;
use tauri::AppHandle;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::ProcessStatus::EnumProcesses;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::{apps_enum, taskbar, tray_learn, window_manager};

const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
/// Games, fullscreen apps, a new Explorer window in front.
const LOOK: Duration = Duration::from_secs(1);
/// While something is in the way.
const RETRY: Duration = Duration::from_secs(10);
/// An app that spins its icon is drawn at most this often.
const REDRAW: Duration = Duration::from_millis(400);

/// One `Shell_NotifyIcon` call, as far as it concerns looks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Said {
    call: u32,
    hwnd: u32,
    /// The icon's id, or its GUID's bytes.
    id: Vec<u8>,
    /// Some(0): the app took its picture away.
    icon: Option<u32>,
    text: Option<String>,
    hidden: Option<bool>,
}

/// Pure: signature, call, then NOTIFYICONDATAW with 32-bit handles.
fn parse(data: &[u8]) -> Option<Said> {
    let at = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if at(0)? != 0x3475_3423 {
        return None;
    }
    let (call, flags) = (at(4)?, at(20)?);
    if ![NIM_ADD, NIM_MODIFY, NIM_DELETE].contains(&call) {
        return None;
    }
    let guid = (flags & 0x20 != 0).then(|| data.get(944..960)).flatten();
    let text = || {
        let units: Vec<u16> = data.get(32..288)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        Some(clean_text(&String::from_utf16_lossy(&units)))
    };
    Some(Said {
        call,
        hwnd: at(12)?,
        id: guid.map_or_else(|| data[16..20].to_vec(), <[u8]>::to_vec),
        icon: if flags & 0x2 != 0 { at(28) } else { None },
        text: if flags & 0x4 != 0 { text() } else { None },
        // The mask says whether the state's NIS_HIDDEN bit counts.
        hidden: if flags & 0x8 != 0 && at(292)? & 0x1 != 0 { Some(at(288)? & 0x1 != 0) } else { None },
    })
}

/// Pure: every line of a hover text, without the direction marks some apps put in.
fn clean_text(text: &str) -> String {
    text.lines().map(super::tray_icons::clean_name).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

/// Pure: two pictures that look alike at tray size. The exe's own is drawn larger, so it is kept while the live one
/// shows the same thing.
fn alike(a: &[u8], b: &[u8]) -> bool {
    const SIDE: u32 = 16;
    let small = |png: &[u8]| {
        let mut img = image::load_from_memory(png).ok()?.to_rgba8();
        for p in img.pixels_mut() {
            let alpha = u32::from(p[3]);
            for c in 0..3 {
                p[c] = (u32::from(p[c]) * alpha / 255) as u8;
            }
        }
        Some(image::imageops::resize(&img, SIDE, SIDE, image::imageops::FilterType::Triangle))
    };
    let (Some(a), Some(b)) = (small(a), small(b)) else { return false };
    let off: u32 = a.as_raw().iter().zip(b.as_raw()).map(|(x, y)| u32::from(x.abs_diff(*y))).sum();
    off / (SIDE * SIDE * 4) < 10
}

struct Icon {
    hwnd: u32,
    id: Vec<u8>,
    hidden: bool,
    text: String,
    /// The last picture as PNG; None: not heard yet.
    png: Option<Vec<u8>>,
    /// `png` for the page, when it does not just show the exe's own icon.
    shown: Option<String>,
}

/// What the bar shows in place of the exe's icon and the registry's name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    pub icon_png: Option<String>,
    pub tip: Option<String>,
}

/// Lower-case exe path → its icons, in the order they were heard.
static ICONS: Lazy<Mutex<HashMap<String, Vec<Icon>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static STANDING: AtomicBool = AtomicBool::new(false);
/// Apps asked for their icon just now: Explorer refuses their second « add » (see `tray_learn::stand_in`).
static ASKED: Lazy<Mutex<(HashSet<u32>, Option<Instant>)>> = Lazy::new(|| Mutex::new((HashSet::new(), None)));

/// Copies still to be drawn (the app may destroy its icon as soon as its call returns), and exes to tell the page about.
#[derive(Default)]
struct Todo {
    draw: HashMap<(String, u32, Vec<u8>), isize>,
    tell: HashSet<String>,
}
static TODO: Lazy<Mutex<Todo>> = Lazy::new(|| Mutex::new(Todo::default()));
static WORK: Condvar = Condvar::new();

pub fn standing() -> bool {
    STANDING.load(Ordering::SeqCst)
}

pub(super) fn asked(pid: u32) -> bool {
    let asked = ASKED.lock();
    asked.1.is_some_and(|t| t.elapsed() < Duration::from_secs(15)) && asked.0.contains(&pid)
}

/// The live look of an app's first visible icon.
pub fn look(exe_lower: &str) -> Look {
    let icons = ICONS.lock();
    let Some(icon) = icons.get(exe_lower).and_then(|l| l.iter().find(|i| !i.hidden && alive(i))) else { return Look::default() };
    Look { icon_png: icon.shown.clone(), tip: Some(icon.text.clone()).filter(|t| !t.is_empty()) }
}

/// From the window (`tray_learn::stand_in`), after Explorer answered: `taken` is what it said.
pub(super) fn heard(data: &[u8], taken: bool) {
    if !standing() {
        return;
    }
    // Whose it is comes before what it says.
    let Some(hwnd) = data.get(12..16).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])) else { return };
    let pid = apps_enum::window_pid(HWND(hwnd as usize as *mut _));
    // Herzbar's own icon follows its theme, and the bar shows its app icon.
    if pid == std::process::id() {
        return;
    }
    let exe = apps_enum::process_image_path(pid).unwrap_or_default().to_ascii_lowercase();
    if exe.is_empty() || tray_learn::is_anti_cheat(&exe) {
        return;
    }
    let Some(said) = parse(data).filter(|s| taken || s.call == NIM_DELETE) else { return };
    let mut icons = ICONS.lock();
    let of_app = icons.entry(exe.clone()).or_default();
    let place = of_app.iter().position(|i| i.hwnd == said.hwnd && i.id == said.id);
    if said.call == NIM_DELETE {
        if let Some(i) = place {
            of_app.remove(i);
        }
    } else {
        let i = place.unwrap_or_else(|| {
            // Windows of an earlier run of the app are gone, and so are their icons.
            of_app.retain(alive);
            of_app.push(Icon { hwnd: said.hwnd, id: said.id.clone(), hidden: false, text: String::new(), png: None, shown: None });
            of_app.len() - 1
        });
        let icon = &mut of_app[i];
        let before = (icon.hidden, icon.text.clone());
        icon.hidden = said.hidden.unwrap_or(icon.hidden);
        if let Some(text) = &said.text {
            icon.text = text.clone();
        }
        if let Some(handle) = said.icon.filter(|h| *h != 0) {
            if let Ok(copy) = unsafe { CopyIcon(HICON(handle as usize as *mut _)) } {
                if let Some(old) = TODO.lock().draw.insert((exe.clone(), said.hwnd, said.id.clone()), copy.0 as isize) {
                    let _ = unsafe { DestroyIcon(HICON(old as *mut _)) };
                }
                WORK.notify_one();
            }
        }
        if (icon.hidden, &icon.text) == (before.0, &before.1) {
            return;
        }
    }
    TODO.lock().tell.insert(exe);
    WORK.notify_one();
}

fn alive(icon: &Icon) -> bool {
    unsafe { IsWindow(Some(HWND(icon.hwnd as usize as *mut _))) }.as_bool()
}

/// No longer listening: a text heard earlier may be old from here on (« Syncing »), so the app's name shows instead.
fn forget_texts() {
    let mut icons = ICONS.lock();
    icons.values_mut().for_each(|l| l.retain(alive));
    icons.retain(|_, l| !l.is_empty());
    let mut todo = TODO.lock();
    for (exe, list) in icons.iter_mut() {
        for icon in list.iter_mut().filter(|i| !i.text.is_empty()) {
            icon.text.clear();
            todo.tell.insert(exe.clone());
        }
    }
    WORK.notify_one();
}

/// The drawing thread: pictures, their files and the page. A shell call for an exe's own icon can take seconds.
fn draw_loop(app: AppHandle) {
    let mut told = HashMap::new();
    loop {
        {
            let mut todo = TODO.lock();
            while todo.draw.is_empty() && todo.tell.is_empty() {
                WORK.wait(&mut todo);
            }
        }
        draw();
        tell(&app, &mut told);
        std::thread::sleep(REDRAW);
    }
}

/// Draws what came in; an unchanged picture (many apps send theirs with every text) tells nobody.
fn draw() {
    let work: Vec<_> = TODO.lock().draw.drain().collect();
    for ((exe, hwnd, id), handle) in work {
        let handle = HICON(handle as *mut _);
        let png = apps_enum::hicon_to_png(handle);
        let _ = unsafe { DestroyIcon(handle) };
        let Some(png) = png else { continue };
        let first = {
            let icons = ICONS.lock();
            let Some(icon) = icons.get(&exe).and_then(|l| l.iter().find(|i| i.hwnd == hwnd && i.id == id)) else { continue };
            if icon.png.as_ref() == Some(&png) {
                continue;
            }
            icon.png.is_none()
        };
        let own = apps_enum::icon_data_url(&exe).and_then(|url| STANDARD.decode(url.split_once(',')?.1).ok());
        let shown = (!own.is_some_and(|own| alike(&own, &png))).then(|| format!("data:image/png;base64,{}", STANDARD.encode(&png)));
        if !first || shown.is_some() {
            remember(&exe);
        }
        if let Some(icon) = ICONS.lock().get_mut(&exe).and_then(|l| l.iter_mut().find(|i| i.hwnd == hwnd && i.id == id)) {
            icon.png = Some(png);
            if icon.shown != shown {
                icon.shown = shown;
                TODO.lock().tell.insert(exe);
            }
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Told {
    exe: String,
    tip: Option<String>,
    /// Only when the picture changed: a countdown in the text comes every second.
    #[serde(skip_serializing_if = "Option::is_none")]
    icon_png: Option<String>,
}

fn tell(app: &AppHandle, told: &mut HashMap<String, Option<String>>) {
    let exes: Vec<String> = TODO.lock().tell.drain().collect();
    for exe in exes {
        let look = look(&exe);
        let changed = told.get(&exe).is_none_or(|t| *t != look.icon_png);
        let icon_png = if changed { look.icon_png.clone().or_else(|| apps_enum::icon_data_url(&exe)) } else { None };
        told.insert(exe.clone(), look.icon_png);
        window_manager::emit_to_docks(app, "tray:live", Told { exe, tip: look.tip, icon_png });
    }
}

// ---------------------------------------------------------------------------------------------
// Apps whose icon is not simply their exe's: asked once the window stands, since their last change was not heard
// ---------------------------------------------------------------------------------------------

fn file() -> PathBuf {
    crate::storage::db::data_dir().join("tray-live.json")
}

static CHANGERS: Lazy<Mutex<Vec<String>>> = Lazy::new(|| Mutex::new(std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()));

fn remember(exe: &str) {
    let mut list = CHANGERS.lock();
    if list.iter().any(|e| e == exe) {
        return;
    }
    list.push(exe.to_string());
    if list.len() > 60 {
        list.remove(0);
    }
    if let Ok(json) = serde_json::to_string(&*list) {
        let _ = std::fs::write(file(), json);
    }
}

fn ask_changers() {
    let list = CHANGERS.lock().clone();
    if list.is_empty() {
        return;
    }
    let own = std::process::id();
    let mut exe_of: HashMap<u32, Option<String>> = HashMap::new();
    let mut ask: Vec<(HWND, u32)> = Vec::new();
    // The window its icon belongs to when that is known, else all of the app's. Never Herzbar itself: its sentinel
    // takes this message for a new Explorer.
    let heard: HashMap<String, HashSet<u32>> = ICONS.lock().iter().map(|(exe, l)| (exe.clone(), l.iter().filter(|i| alive(i)).map(|i| i.hwnd).collect())).collect();
    for h in tray_learn::top_level() {
        let pid = apps_enum::window_pid(h);
        let exe = exe_of.entry(pid).or_insert_with(|| {
            apps_enum::process_image_path(pid).map(|p| p.to_ascii_lowercase()).filter(|p| pid != own && list.contains(p) && !tray_learn::is_anti_cheat(p))
        });
        let Some(exe) = exe else { continue };
        if heard.get(exe.as_str()).is_none_or(|l| l.is_empty() || l.contains(&(h.0 as usize as u32))) {
            ask.push((h, pid));
        }
    }
    *ASKED.lock() = (ask.iter().map(|(_, pid)| *pid).collect(), Some(Instant::now()));
    unsafe {
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        for (h, _) in ask {
            let _ = PostMessageW(Some(h), created, WPARAM(0), LPARAM(0));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The window's thread
// ---------------------------------------------------------------------------------------------

/// Started by the first page that lists tray icons; does nothing the second time.
pub fn start(app: &AppHandle) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let drawer = app.clone();
    let _ = std::thread::Builder::new().name("lucent-tray-draw".into()).spawn(move || draw_loop(drawer));
    let _ = std::thread::Builder::new().name("lucent-tray-live".into()).spawn(move || {
        let mut said = String::new();
        loop {
            // Before the look at what runs: a game that starts during it counts as new.
            let known = processes();
            let why = if window_manager::overlays_hidden() { Some("a fullscreen app is in front".to_string()) } else { tray_learn::blocked() };
            let why = why.or_else(|| stand(known).err());
            // One log line per kind of reason, not per video.
            if let Some(why) = why {
                if why != said {
                    crate::win32::exit_log(&format!("tray icons: not listening: {why}"));
                    said = why;
                }
                super::presence::pause(RETRY, RETRY * 6);
            } else {
                std::thread::sleep(LOOK * 2);
            }
        }
    });
}

fn processes() -> HashSet<u32> {
    let mut pids = vec![0u32; 4096];
    let mut bytes = 0u32;
    if unsafe { EnumProcesses(pids.as_mut_ptr(), (pids.len() * 4) as u32, &mut bytes) }.is_err() {
        return HashSet::new();
    }
    pids.truncate(bytes as usize / 4);
    pids.into_iter().collect()
}

/// Listens until a game or fullscreen app opens or Explorer ends (Ok), or says why it could not begin.
fn stand(mut known: HashSet<u32>) -> Result<(), String> {
    let (hwnd, real, explorer) = {
        let _one = tray_learn::BUSY.lock();
        let real = taskbar::explorer_tray().ok_or("no Explorer tray")?;
        if unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok() != Some(real) {
            return Err("another program stands in for the tray".into());
        }
        if apps_enum::window_pid(real) != apps_enum::window_pid(unsafe { GetShellWindow() }) {
            return Err("the tray is not Explorer's".into());
        }
        let explorer = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, apps_enum::window_pid(real)) }.map_err(|e| format!("Explorer cannot be watched: {e}"))?;
        let Some(hwnd) = tray_learn::open_window(real) else {
            let _ = unsafe { CloseHandle(explorer) };
            return Err("the window could not open".into());
        };
        STANDING.store(true, Ordering::SeqCst);
        // Once per run: a « not listening » before it was only for a while.
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::SeqCst) {
            crate::win32::exit_log("tray icons: listening");
        }
        (hwnd, real, explorer)
    };
    ask_changers();
    let mut looked = Instant::now();
    loop {
        let wait = if super::presence::away() { LOOK * 5 } else { LOOK };
        let woke = unsafe { MsgWaitForMultipleObjects(Some(&[explorer]), false, wait.as_millis() as u32, QS_ALLINPUT) };
        if woke == WAIT_OBJECT_0 {
            break;
        }
        tray_learn::serve();
        if looked.elapsed() < LOOK {
            continue;
        }
        looked = Instant::now();
        let now = processes();
        let new: Vec<u32> = now.difference(&known).copied().collect();
        // The last one also sees a video on another screen. Explorer can drop its tray window without ending.
        if window_manager::overlays_hidden() || tray_learn::games_among(&new) || !unsafe { IsWindow(Some(real)) }.as_bool() || tray_learn::fullscreen().is_some() {
            break;
        }
        known = now;
        tray_learn::share_taskband(hwnd, real);
        if unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok() != Some(hwnd) {
            tray_learn::raise(hwnd);
        }
    }
    // Not under BUSY: a menu being learned holds it for two seconds, and nobody would serve this window meanwhile.
    STANDING.store(false, Ordering::SeqCst);
    tray_learn::close_window(hwnd);
    let _ = unsafe { CloseHandle(explorer) };
    forget_texts();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(set: &[(usize, u32)], text: &str) -> Vec<u8> {
        let mut d = vec![0u8; 8 + 956];
        for (o, v) in [(0, 0x3475_3423)].iter().chain(set) {
            d[*o..*o + 4].copy_from_slice(&v.to_le_bytes());
        }
        for (i, c) in text.encode_utf16().enumerate() {
            d[32 + i * 2..34 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        d
    }

    #[test]
    fn a_change_is_read_from_what_the_app_tells_windows() {
        // Awake switched on for an hour: icon and text at once.
        let s = parse(&data(&[(4, NIM_MODIFY), (12, 0x50A), (16, 1000), (20, 0x7), (24, 0x8001), (28, 0x1234)], "PowerToys Awake\r\n59 min left")).unwrap();
        assert_eq!((s.call, s.hwnd, s.id.as_slice(), s.icon), (NIM_MODIFY, 0x50A, &1000u32.to_le_bytes()[..], Some(0x1234)));
        assert_eq!(s.text.as_deref(), Some("PowerToys Awake\n59 min left"));
        assert_eq!(s.hidden, None);
        // Only the text; what is not flagged is not read, whatever is in its place.
        let s = parse(&data(&[(4, NIM_MODIFY), (12, 1), (20, 0x4), (28, 99)], "58 min left")).unwrap();
        assert_eq!((s.icon, s.text.as_deref()), (None, Some("58 min left")));
        // Hidden and shown again, by the state's mask.
        assert_eq!(parse(&data(&[(4, NIM_MODIFY), (20, 0x8), (288, 1), (292, 1)], "")).unwrap().hidden, Some(true));
        assert_eq!(parse(&data(&[(4, NIM_MODIFY), (20, 0x8), (288, 0), (292, 1)], "")).unwrap().hidden, Some(false));
        assert_eq!(parse(&data(&[(4, NIM_MODIFY), (20, 0x8), (288, 1), (292, 2)], "")).unwrap().hidden, None);
        // An icon known by its GUID.
        assert_eq!(parse(&data(&[(4, NIM_MODIFY), (16, 5), (20, 0x20), (944, 7)], "")).unwrap().id.len(), 16);
        // Focus and version calls, other senders, cut-off data.
        assert_eq!(parse(&data(&[(4, 4)], "")), None);
        assert_eq!(parse(&[0u8; 964]), None);
        assert_eq!(parse(&data(&[(4, NIM_ADD), (20, 0x7)], "x")[..20]), None);
    }

    #[test]
    fn a_gray_icon_is_not_the_blue_one_and_a_small_copy_is_the_same() {
        let disc = |side: u32, rgb: [u8; 3]| {
            let img = image::RgbaImage::from_fn(side, side, |x, y| {
                let (dx, dy) = (x as f32 + 0.5 - side as f32 / 2.0, y as f32 + 0.5 - side as f32 / 2.0);
                image::Rgba(if (dx * dx + dy * dy).sqrt() < side as f32 * 0.4 { [rgb[0], rgb[1], rgb[2], 255] } else { [0; 4] })
            });
            let mut png = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            png
        };
        let blue = disc(64, [0, 103, 192]);
        assert!(alike(&blue, &disc(32, [0, 103, 192])));
        assert!(!alike(&blue, &disc(32, [120, 120, 120])));
        assert!(!alike(&blue, b"not a picture"));
    }
}
