//! A one-time check, never part of the app (test builds only): which window, message and icon id an app gave Windows
//! for its tray icon. `tray_icons::tray_host` needs those to open the app's own menu, and closed-source apps (OneDrive,
//! Steam, Riot Client) publish them nowhere (Richard, 2026-12-22, approved this run).
//!
//! `Shell_NotifyIcon` hands every icon to the first window of class `Shell_TrayWnd` as WM_COPYDATA. For a few seconds a
//! hidden window of that class stands in front of Explorer's, notes what comes in and passes everything on unchanged, so
//! Explorer answers as always. Only the apps in `TARGETS` are asked to register again. Tooltips are never read.
//!
//! Run: `LUCENT_LEARN_RUN=1 cargo test learn_tray_callbacks -- --ignored --nocapture`

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, w};

use super::{apps_enum, from_wide};

const TARGETS: [&str; 3] = ["onedrive.exe", "steam.exe", "riotclientservices.exe"];
/// Anti-cheat: nothing is touched while one of these runs.
const REFUSE: [&str; 2] = ["vgtray.exe", "vgc.exe"];
const LONGEST: Duration = Duration::from_secs(8);

/// What one Shell_NotifyIcon call says about its icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Note {
    /// NIM_ADD 0, NIM_MODIFY 1, NIM_DELETE 2, NIM_SETFOCUS 3, NIM_SETVERSION 4.
    call: u32,
    hwnd: u32,
    uid: u32,
    /// Only when the call sets it (NIF_MESSAGE).
    callback: Option<u32>,
    /// Only for NIM_SETVERSION.
    version: Option<u32>,
    guid: bool,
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
        version: if call == 4 { at(808) } else { None },
        guid: flags & 0x20 != 0,
    })
}

static REAL: AtomicIsize = AtomicIsize::new(0);
static NOTES: Mutex<BTreeSet<Note>> = Mutex::new(BTreeSet::new());

unsafe extern "system" fn stand_in(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA && l.0 != 0 {
        let cds = unsafe { &*(l.0 as *const COPYDATASTRUCT) };
        if cds.dwData == 1 && !cds.lpData.is_null() {
            let data = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
            if let Some(n) = parse(data) {
                let mut notes = NOTES.lock();
                if notes.len() < 500 {
                    notes.insert(n);
                }
            }
        }
    }
    if matches!(msg, WM_COPYDATA | WM_COMMAND) || msg >= WM_USER {
        let mut answer = 0usize;
        // Not SMTO_BLOCK: Explorer may ask the sender something meanwhile. A hung Explorer never holds an app for long.
        unsafe { SendMessageTimeoutW(HWND(REAL.load(Ordering::SeqCst) as *mut _), msg, w, l, SMTO_ABORTIFHUNG, 3000, Some(&mut answer)) };
        return LRESULT(answer as isize);
    }
    if msg == WM_CLOSE {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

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
        let _ = windows::Win32::Foundation::CloseHandle(snap);
    }
    out
}

fn top_level() -> Vec<HWND> {
    unsafe extern "system" fn cb(hwnd: HWND, l: LPARAM) -> BOOL {
        unsafe { &mut *(l.0 as *mut Vec<HWND>) }.push(hwnd);
        BOOL(1)
    }
    let mut out: Vec<HWND> = Vec::new();
    let _ = unsafe { EnumWindows(Some(cb), LPARAM(&mut out as *mut _ as isize)) };
    out
}

fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    from_wide(&buf[..len])
}

#[test]
fn a_tray_message_is_read_without_its_text() {
    let mut data = vec![0u8; 968];
    for (o, v) in [(0, 0x3475_3423u32), (4, 0), (8, 956), (12, 0x1234), (16, 501), (20, 0x1 | 0x2 | 0x4), (24, 0x8064), (808, 4)] {
        data[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    let add = Note { call: 0, hwnd: 0x1234, uid: 501, callback: Some(0x8064), version: None, guid: false };
    assert_eq!(parse(&data), Some(add));
    data[4] = 4;
    data[20] = 0x20;
    assert_eq!(parse(&data), Some(Note { call: 4, callback: None, version: Some(4), guid: true, ..add }));
    data[0] = 0;
    assert_eq!(parse(&data), None);
    assert_eq!(parse(&[1, 2, 3]), None);
}

#[test]
#[ignore = "stands in for the Windows tray for a few seconds"]
fn learn_tray_callbacks() {
    // `--ignored` alone (every live test at once) must not start this.
    if std::env::var("LUCENT_LEARN_RUN").as_deref() != Ok("1") {
        println!("learn: not started (LUCENT_LEARN_RUN is not 1)");
        return;
    }
    let procs = exe_names();
    assert!(!procs.is_empty(), "the process list cannot be read");
    if let Some((_, exe)) = procs.iter().find(|(_, e)| REFUSE.contains(&e.as_str())) {
        panic!("not started: {exe} is running");
    }
    let state = unsafe { SHQueryUserNotificationState() }.expect("notification state");
    assert!(![QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_PRESENTATION_MODE].contains(&state), "not started: a fullscreen app is in front");
    let name_of = |pid: u32| procs.iter().find(|(p, _)| *p == pid).map_or("?", |(_, e)| e.as_str());
    let real = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.expect("Explorer's taskbar");
    assert_eq!(name_of(apps_enum::window_pid(real)), "explorer.exe", "not started: another program already stands in for the tray");
    REAL.store(real.0 as isize, Ordering::SeqCst);

    // Whatever happens below, the process (and its window with it) is gone after this.
    std::thread::spawn(|| {
        std::thread::sleep(LONGEST + Duration::from_secs(4));
        println!("learn: stopped by the time limit");
        std::process::exit(3);
    });

    let wins: Vec<HWND> = top_level().into_iter().filter(|h| TARGETS.contains(&name_of(apps_enum::window_pid(*h)))).collect();
    let asked: BTreeSet<&str> = wins.iter().map(|h| name_of(apps_enum::window_pid(*h))).collect();
    assert!(!asked.is_empty(), "not started: none of {TARGETS:?} is running");
    println!("learn: asking {asked:?}");
    unsafe {
        let instance = GetModuleHandleW(None).expect("module").into();
        let class = WNDCLASSW { lpfnWndProc: Some(stand_in), hInstance: instance, lpszClassName: w!("Shell_TrayWnd"), ..Default::default() };
        assert_ne!(RegisterClassW(&class), 0, "window class");
        let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("Shell_TrayWnd"), None, WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None).expect("window");
        let raise = || {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        };
        raise();
        println!("learn: in front of Explorer's: {}", FindWindowW(w!("Shell_TrayWnd"), None).is_ok_and(|h| h == hwnd));
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        for h in &wins {
            let _ = PostMessageW(Some(*h), created, WPARAM(0), LPARAM(0));
        }
        let start = Instant::now();
        let mut raised = Instant::now();
        while start.elapsed() < LONGEST {
            MsgWaitForMultipleObjects(None, false, 50, QS_ALLINPUT);
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            if raised.elapsed() > Duration::from_millis(100) {
                raise();
                raised = Instant::now();
            }
            let heard: BTreeSet<&str> = NOTES.lock().iter().filter(|n| n.callback.is_some()).map(|n| name_of(apps_enum::window_pid(HWND(n.hwnd as usize as *mut _)))).collect();
            if start.elapsed() > Duration::from_secs(3) && asked.is_subset(&heard) {
                break;
            }
        }
        // Classes first: a window can be gone a moment later.
        let lines: Vec<String> = NOTES
            .lock()
            .iter()
            .map(|n| {
                let h = HWND(n.hwnd as usize as *mut _);
                format!("learn: {} class={:?} uid={} guid={} call={} callback={:x?} version={:?}", name_of(apps_enum::window_pid(h)), class_of(h), n.uid, n.guid, n.call, n.callback, n.version)
            })
            .collect();
        let _ = DestroyWindow(hwnd);
        println!("learn: handed back to Explorer after {} ms: {}", start.elapsed().as_millis(), FindWindowW(w!("Shell_TrayWnd"), None).is_ok_and(|h| h == real));
        for l in lines {
            println!("{l}");
        }
    }
}
