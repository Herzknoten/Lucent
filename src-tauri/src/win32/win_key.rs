//! « La touche Windows ouvre le menu Herzbar » (`winKeyMenu`) / « … la recherche » (`winKeySearch`): a
//! `WH_KEYBOARD_LL` hook on its own thread turns every *lone* Windows key press-and-release into a toggle of Herzbar's
//! Start menu (or search) instead of Windows' Start (`winkey:press`; the menu wins when both are on). Press 1 opens
//! it, press 2 closes it, press 3 opens it again: the dock flips its own open state, so a menu closed by a click
//! outside or Esc is never out of step. Windows Start never opens from a lone press.
//! The Win key press is held back until it is clear what it is for: released alone, Windows never saw it, so Start
//! cannot open (masking the release behind another key, vk 0xE8 or Ctrl, did not stop the Windows 11 shell); any
//! other key first (Win+E, Win+Shift+S…), and the held Win press is injected right there, inside the hook, before
//! that key goes on, so every shortcut still works. Injected events (ours included) are never looked at.
//! Start keeps working whenever the hook is absent or steps aside: setting off, no Start button / Search widget on
//! the dock (the dock decides, `set_win_key_search`), app quit (unhooked at exit, and Windows drops LL hooks with
//! the process), the dock hidden behind a fullscreen app, or an elevated foreground window (UIPI would drop the
//! replayed Win press there). Ctrl+Alt+Shift+R and the tray menu stay the escapes if the dock stops answering.
//!
//! **The hook lives in a helper process** (`lucent.exe --lucent-winkey`, no window, exits with Herzbar): Windows
//! never calls a low-level keyboard hook of the process that owns the foreground window (measured 2026-12-04: with
//! the dock focused our in-process hook saw no Win press, another process's hook saw it), so the press that should
//! close the open menu went to Windows Start. The helper posts each toggle to the dock process's `lucent-winkey`
//! thread, which brings the dock forward and emits `winkey:press`.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, AtomicU64, Ordering};

use once_cell::sync::OnceCell;
use tauri::{AppHandle, Emitter};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;

/// What the hook does with one key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    /// A Win press (or its auto-repeat) held back: Windows does not see it.
    Swallow,
    /// First other key while Win is held back: inject the Win press, then let this key through.
    ReplayWin,
    /// The release of a lone Win press Windows never saw: swallowed, the Herzbar menu toggles.
    Toggle,
    /// Win+1 … Win+9, Win+0 while Win is held back: swallowed, the dock opens or focuses its Nth app
    /// (0 = the 10th), like the Windows taskbar. The Win release that follows is swallowed too.
    Digit(u8),
    /// Digits-only mode (the lone-Win menu off): Windows had this Win press and saw a digit go missing, so a
    /// masking key tap goes first, then the release passes and Start does not open.
    MaskRelease,
}

/// Digits-only mode (Richard, 2026-12-09: Win+1/2/3 stopped opening the bar's apps once « Windows key opens the
/// Herzbar menu » was off): Win goes to Windows untouched, only the digit of a Win+digit is taken. `down` = the Win vk
/// physically held, `used` = a digit was taken during it. `take` (read on a digit press only): the hook may take it.
pub fn digits_only(down: u32, used: bool, vk: u32, pressed: bool, injected: bool, take: impl FnOnce() -> bool) -> (u32, bool, Verdict) {
    let is_win = vk == VK_LWIN || vk == VK_RWIN;
    if injected {
        return (down, used, Verdict::Pass);
    }
    if is_win && pressed {
        return if down == 0 { (vk, false, Verdict::Pass) } else { (down, used, Verdict::Pass) };
    }
    if is_win && vk == down {
        return (0, false, if used { Verdict::MaskRelease } else { Verdict::Pass });
    }
    if pressed && down != 0 {
        if let Some(n) = digit(vk) {
            if take() {
                return (down, true, Verdict::Digit(n));
            }
        }
    }
    (down, used, Verdict::Pass)
}

pub const VK_LWIN: u32 = 0x5B;
pub const VK_RWIN: u32 = 0x5C;

/// Pure lone-Win state machine (unit tested). `down` = the Win vk held (0: none), `chord` = Windows has that
/// Win press (replayed for a shortcut, or never held back), so its release is Windows' too. `take_over`, read
/// only on a fresh Win press: the hook may hold it back.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WinKey {
    pub down: u32,
    pub chord: bool,
    /// This press was used: Win+digit (the dock's Nth app), or another program's shortcut (an injected key while Win
    /// is held back: PowerToys Keyboard Manager remapping Win+E, Richard 2026-12-09). Its release is neither a toggle
    /// nor Windows'.
    pub used: bool,
}

const VK_0: u32 = 0x30;
const VK_9: u32 = 0x39;

fn digit(vk: u32) -> Option<u8> {
    (VK_0..=VK_9).contains(&vk).then(|| (vk - VK_0) as u8)
}

impl WinKey {
    pub fn key(self, vk: u32, pressed: bool, take_over: bool) -> (WinKey, Verdict) {
        let is_win = vk == VK_LWIN || vk == VK_RWIN;
        if is_win && pressed && self.down == 0 {
            // A new press: `chord` resets here only, never on auto-repeat.
            return (WinKey { down: vk, chord: !take_over, used: false }, if take_over { Verdict::Swallow } else { Verdict::Pass });
        }
        if is_win && self.down == vk {
            return match (pressed, self.chord) {
                (true, false) => (self, Verdict::Swallow), // auto-repeat, still held back
                (true, true) => (self, Verdict::Pass),
                (false, false) if self.used => (WinKey::default(), Verdict::Swallow),
                (false, false) => (WinKey::default(), Verdict::Toggle),
                (false, true) => (WinKey::default(), Verdict::Pass),
            };
        }
        // Win+digit while Win is held back: the dock's Nth app. Digit releases and repeats are not decided here: the
        // hook remembers which digit presses it swallowed (`OWNED_DIGITS`) and treats each key's events alike.
        if pressed && self.down != 0 && !self.chord {
            if let Some(n) = digit(vk) {
                return (WinKey { used: true, ..self }, Verdict::Digit(n));
            }
        }
        // Any other key (or the other Win key) pressed while Win is held back: a shortcut.
        if pressed && self.down != 0 && !self.chord {
            return (WinKey { chord: true, ..self }, Verdict::ReplayWin);
        }
        (self, Verdict::Pass)
    }

    /// One hook event: injected ones (our replayed Win press and VK_MASK tap, other apps' SendInput) pass untouched.
    /// One exception: another program's injected key while Win is held back means that program acted on Win plus a
    /// key this hook never saw (a remapper whose hook ran first swallowed it: PowerToys turns Win+E into "run
    /// program" and injects its own keys around it), so the Win release must not open the menu.
    pub fn event(self, vk: u32, pressed: bool, flags: u32, extra_info: usize, take_over: bool) -> (WinKey, Verdict) {
        use windows::Win32::UI::WindowsAndMessaging::LLKHF_INJECTED;
        if flags & LLKHF_INJECTED.0 != 0 {
            let foreign = extra_info != OWN_INPUT && vk != VK_LWIN && vk != VK_RWIN;
            if foreign && self.down != 0 && !self.chord {
                return (WinKey { used: true, ..self }, Verdict::Pass);
            }
            return (self, Verdict::Pass);
        }
        self.key(vk, pressed, take_over)
    }
}

/// `dwExtraInfo` on our own injected events (the hook skips every injected event anyway).
const OWN_INPUT: usize = 0x5747_4C53; // "WGLS"
/// Unassigned key tapped before the dock takes the foreground (Windows lets the sender of the last input do it).
const VK_MASK: u16 = 0xE8;
/// Helper -> the dock process's `lucent-winkey` thread: a lone Win press, toggle the menu.
const WM_OPEN_SEARCH: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x31;
/// Re-register the hook so it is called first again (posted 150 ms after a foreground change).
const WM_REHOOK: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x33;
/// Helper -> dock process: Win+digit, `wParam` = the digit.
const WM_DIGIT: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x35;
/// Helper -> dock process: the Windows key went physically down (`wParam` 1) or up (0), with Win+digit on: the
/// bar shows its 1 … 9, 0 badges while it is held (Richard, 2026-12-10).
const WM_WIN_HELD: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x36;
/// Helper: the input desktop came back from the lock screen (or a UAC prompt): reset the Win key (see `unlocked`).
const WM_UNLOCKED: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x37;
/// Helper: `KBDLLHOOKSTRUCT.time` of the physical Win press (ms, wraps).
static WIN_DOWN_AT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Held this long, Win was held to look (the bar's number badges show after 450 ms), not tapped: its release opens
/// neither Start nor the Herzbar menu (Richard, 2026-12-10).
pub const LONG_HOLD_MS: u32 = 450;
pub fn long_hold(down_at: u32, now: u32) -> bool {
    now.wrapping_sub(down_at) >= LONG_HOLD_MS
}
/// Helper: the Windows key is physically down (auto-repeat sends more presses: only the edges are posted).
static WIN_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Delays between a foreground change and the re-registrations: WebView2 installs its hook as it takes focus,
/// sometimes a few hundred ms late.
const REHOOK_DELAYS: [u64; 2] = [150, 600];

/// Command-line flag of the helper process: `--lucent-winkey <dock process thread id> <dock hwnd> <dock pid>`.
pub const WINKEY_FLAG: &str = "--lucent-winkey";

/// Helper: foreground changed. Windows calls the most recently installed low-level keyboard hook first, and a
/// focused WebView2 (the dock with the Herzbar menu open) installs its own, which took the Windows key before ours.
/// Re-registering ours after each foreground change keeps it first.
unsafe extern "system" fn foreground_changed(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    let tid = HOOK_THREAD.load(Ordering::SeqCst);
    let _ = std::thread::Builder::new().name("lucent-winkey-rehook".into()).spawn(move || {
        let mut slept = 0;
        for at in REHOOK_DELAYS {
            std::thread::sleep(std::time::Duration::from_millis(at - slept));
            slept = at;
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(tid, WM_REHOOK, WPARAM(0), LPARAM(0));
            }
        }
    });
}

/// Dock process: its `lucent-winkey` thread. Helper: the hook thread.
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
const HOOK_STARTING: u32 = u32::MAX;
/// Helper: the dock process's thread that toggles the menu.
static TARGET_THREAD: AtomicU32 = AtomicU32::new(0);
/// `WinKey`, lock-free: only the helper's hook thread touches them.
static WIN_DOWN: AtomicU32 = AtomicU32::new(0);
static WIN_CHORD: AtomicBool = AtomicBool::new(false);
static WIN_DIGITS: AtomicBool = AtomicBool::new(false);
/// Helper: what it does, from its command line (`MODE_LONE_WIN` | `MODE_DIGITS`).
static HELPER_MODE: AtomicU8 = AtomicU8::new(MODE_LONE_WIN | MODE_DIGITS);
/// Dock process: the mode the running helper was started with (0: none), and whether the dock wants the lone Win key.
static RUNNING_MODE: AtomicU8 = AtomicU8::new(0);
static LONE_WANTED: AtomicBool = AtomicBool::new(false);
pub const MODE_LONE_WIN: u8 = 1;
pub const MODE_DIGITS: u8 = 2;
/// The foreground window when the held-back Win press went down.
static FG_AT_WIN_DOWN: AtomicIsize = AtomicIsize::new(0);
static DOCK: AtomicIsize = AtomicIsize::new(0);
static APP: OnceCell<AppHandle> = OnceCell::new();
/// Dock process: lone Win presses handed to the dock page (`winkey:press` carries the number), and the last it answered.
static PRESSES: AtomicU64 = AtomicU64::new(0);
static ANSWERED: AtomicU64 = AtomicU64::new(0);
/// A dock page that has not answered a press after this long is gone (renderer crashed or hung).
const ANSWER_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);
const VK_CONTROL: u16 = 0x11;
const VK_ESCAPE: u16 = 0x1B;

/// The dock wants (or no longer wants) the lone Windows key: its Start button / Search widget (`set_win_key_search`).
pub fn set_lone_wanted(app: &AppHandle, wanted: bool) {
    LONE_WANTED.store(wanted, Ordering::SeqCst);
    apply(app);
}

/// Run the helper in the mode the dock and settings ask for: the lone-Win menu, Win+digit (`winKeyDigits`, on by
/// default, independent of the menu), both, or none. A mode change restarts the helper.
pub fn apply(app: &AppHandle) {
    use tauri::Manager;
    let digits = app.state::<crate::AppState>().settings.read().win_key_digits;
    let mode = if LONE_WANTED.load(Ordering::SeqCst) { MODE_LONE_WIN } else { 0 } | if digits { MODE_DIGITS } else { 0 };
    if mode == 0 {
        set_enabled(app, None);
        return;
    }
    let Some(dock) = app.get_webview_window("dock").and_then(|w| w.hwnd().ok()) else { return };
    let dock = HWND(dock.0 as *mut core::ffi::c_void);
    if RUNNING_MODE.load(Ordering::SeqCst) != mode {
        set_enabled(app, None);
    }
    RUNNING_MODE.store(mode, Ordering::SeqCst);
    start(app, dock, mode);
}

/// Stop the helper (`None`; Start is Windows' again at once). `Some` restarts it as `apply` decides.
pub fn set_enabled(app: &AppHandle, dock: Option<HWND>) {
    use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
    let _ = APP.set(app.clone());
    if dock.is_some() {
        return apply(app);
    }
    RUNNING_MODE.store(0, Ordering::SeqCst);
    let tid = HOOK_THREAD.swap(0, Ordering::SeqCst);
    if tid != 0 && tid != HOOK_STARTING {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

/// Start the helper process (idempotent); it is killed by the thread that started it, and exits with Herzbar.
fn start(app: &AppHandle, dock: HWND, mode: u8) {
    let _ = APP.set(app.clone());
    let dock = dock.0 as isize;
    DOCK.store(dock, Ordering::SeqCst);
    if HOOK_THREAD.compare_exchange(0, HOOK_STARTING, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    let spawned = std::thread::Builder::new().name("lucent-winkey".into()).spawn(move || unsafe {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::{CREATE_NO_WINDOW, DETACHED_PROCESS, GetCurrentThreadId};
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, TranslateMessage, WM_USER};
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
        let tid = GetCurrentThreadId();
        if HOOK_THREAD.compare_exchange(HOOK_STARTING, tid, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            return; // turned off before it started
        }
        let helper = std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
                .args([WINKEY_FLAG.to_string(), tid.to_string(), dock.to_string(), std::process::id().to_string(), mode.to_string()])
                .creation_flags(CREATE_NO_WINDOW.0 | DETACHED_PROCESS.0)
                .spawn()
        });
        match helper {
            Ok(mut helper) => {
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    if msg.message == WM_OPEN_SEARCH {
                        let _ = std::thread::Builder::new().name("lucent-winkey-open".into()).spawn(open_search);
                        continue;
                    }
                    if msg.message == WM_WIN_HELD {
                        if let Some(app) = APP.get() {
                            let _ = app.emit_to("dock", "winkey:held", msg.wParam.0 != 0);
                        }
                        continue;
                    }
                    if msg.message == WM_DIGIT {
                        let n = msg.wParam.0 as u8;
                        let _ = std::thread::Builder::new().name("lucent-winkey-digit".into()).spawn(move || open_nth(n));
                        continue;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                // Windows drops the helper's hook with its process: Start is back at once.
                let _ = helper.kill();
                let _ = helper.wait();
            }
            Err(err) => eprintln!("[lucent] could not start the Windows key helper: {err}"),
        }
        let _ = HOOK_THREAD.compare_exchange(tid, 0, Ordering::SeqCst, Ordering::SeqCst);
    });
    if spawned.is_err() {
        HOOK_THREAD.store(0, Ordering::SeqCst);
    }
}

/// Helper process entry point (`args` = what follows `WINKEY_FLAG`). Hooks the keyboard until Herzbar exits.
pub fn run_helper(args: &[String]) {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{GetCurrentThreadId, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, EVENT_SYSTEM_FOREGROUND, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, WH_KEYBOARD_LL, WINEVENT_OUTOFCONTEXT, WM_USER,
    };
    let num = |i: usize| args.get(i).and_then(|a| a.parse::<i64>().ok());
    let (Some(target), Some(dock), Some(pid)) = (num(0), num(1), num(2)) else { return };
    HELPER_MODE.store(num(3).map_or(MODE_LONE_WIN | MODE_DIGITS, |m| m as u8), Ordering::SeqCst);
    wlog_start();
    wlog(format!("helper started, pid {}, mode {}, Win down per Windows: {}", std::process::id(), HELPER_MODE.load(Ordering::SeqCst), async_win()));
    unsafe {
        // Herzbar gone (quit, crash, hard kill): so is the hook.
        let Ok(lucent) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid as u32) else { return };
        let lucent = lucent.0 as isize;
        let _ = std::thread::Builder::new().name("lucent-winkey-watch".into()).spawn(move || {
            WaitForSingleObject(windows::Win32::Foundation::HANDLE(lucent as *mut core::ffi::c_void), INFINITE);
            std::process::exit(0);
        });
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
        HOOK_THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
        // Back from the lock screen: tell the hook thread (see `unlocked`).
        let hook_tid = GetCurrentThreadId();
        let _ = std::thread::Builder::new().name("lucent-winkey-unlock".into()).spawn(move || {
            let mut was_default = true;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(700));
                let now = input_desktop_is_default();
                if now != was_default {
                    wlog(format!("input desktop {}", if now { "back to Default" } else { "left Default (lock / UAC)" }));
                }
                if now && !was_default {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(hook_tid, WM_UNLOCKED, WPARAM(0), LPARAM(0));
                }
                was_default = now;
            }
        });
        // The lock screen on Windows 11 runs on the normal desktop and a Hello unlock is quick, so the poll above can
        // miss a whole lock (Richard, 2026-12-13: Win stuck again after unlocking on build 101). Windows' own
        // session events catch every unlock.
        session_events(hook_tid);
        TARGET_THREAD.store(target as u32, Ordering::SeqCst);
        DOCK.store(dock as isize, Ordering::SeqCst);
        // Out of context: posted to this thread's queue, Herzbar's own windows included.
        let events = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(foreground_changed), 0, 0, WINEVENT_OUTOFCONTEXT);
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let Ok(mut hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), Some(instance.into()), 0) else { return };
        // This thread must stay free to answer the hook at once: Windows skips (and then drops) a busy one.
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_UNLOCKED {
                wlog(format!("unlock handled (source {}), hook state down {:#x} chord {} used {}, Win down per Windows: {}", msg.wParam.0, WIN_DOWN.load(Ordering::SeqCst), WIN_CHORD.load(Ordering::SeqCst), WIN_DIGITS.load(Ordering::SeqCst), async_win()));
                // Build 129: a fresh hook first (Windows silently drops a low-level hook that answered late while the
                // desktop switched), then the releases on their own thread: they sleep, and this thread must stay free
                // to answer the hook.
                match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), Some(instance.into()), 0) {
                    Ok(fresh) => {
                        let _ = UnhookWindowsHookEx(hook);
                        hook = fresh;
                    }
                    Err(e) => wlog(format!("re-hook after unlock failed: {e}")),
                }
                let _ = std::thread::Builder::new().name("lucent-winkey-unlock".into()).spawn(unlocked);
                continue;
            }
            if msg.message == WM_REHOOK {
                // New hook first, then drop the old one: no gap where the key would reach Windows.
                if let Ok(fresh) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), Some(instance.into()), 0) {
                    let _ = UnhookWindowsHookEx(hook);
                    hook = fresh;
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(hook);
        let _ = UnhookWinEvent(events);
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, PostThreadMessageW, WM_KEYDOWN, WM_SYSKEYDOWN};
    if code == HC_ACTION as i32 {
        let info = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let pressed = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let is_win = info.vkCode == VK_LWIN || info.vkCode == VK_RWIN;
        if is_win && pressed && info.flags.0 & LLKHF_INJECTED.0 == 0 {
            PHYS_WIN_SINCE_UNLOCK.store(true, Ordering::SeqCst);
        }
        // Win+L: the lock screen will take the Win release. Released for Windows right after the L press (which
        // locks), while the normal desktop still has the keyboard, so nothing is held down on the way back.
        if pressed && info.vkCode == VK_L && info.flags.0 & LLKHF_INJECTED.0 == 0 && win_down_anywhere() && !modifier_held() {
            wlog("Win+L seen: releasing Win in 40 ms".into());
            let _ = std::thread::Builder::new().name("lucent-winkey-lock".into()).spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(40));
                forget_win("after Win+L");
            });
        }
        // A Win release after a long hold (see `LONG_HOLD_MS`), read before the edge below resets the state.
        let held_long = is_win && !pressed && info.flags.0 & LLKHF_INJECTED.0 == 0 && WIN_HELD.load(Ordering::SeqCst) && long_hold(WIN_DOWN_AT.load(Ordering::SeqCst), info.time);
        if is_win && pressed && info.flags.0 & LLKHF_INJECTED.0 == 0 && !WIN_HELD.load(Ordering::SeqCst) {
            WIN_DOWN_AT.store(info.time, Ordering::SeqCst);
        }
        if is_win && info.flags.0 & LLKHF_INJECTED.0 == 0 && HELPER_MODE.load(Ordering::SeqCst) & MODE_DIGITS == 0 {
            WIN_HELD.store(pressed, Ordering::SeqCst);
        }
        if is_win && info.flags.0 & LLKHF_INJECTED.0 == 0 && HELPER_MODE.load(Ordering::SeqCst) & MODE_DIGITS != 0 && WIN_HELD.swap(pressed, Ordering::SeqCst) != pressed {
            let tid = TARGET_THREAD.load(Ordering::SeqCst);
            let _ = unsafe { PostThreadMessageW(tid, WM_WIN_HELD, WPARAM(pressed as usize), LPARAM(0)) };
        }
        // A digit whose press the hook took (Win+N): its repeats and its release are ours too, whatever Win does
        // meanwhile; a digit pressed before Win keeps going to the app that got its press.
        if info.flags.0 & LLKHF_INJECTED.0 == 0 {
            if let Some(n) = digit(info.vkCode) {
                let bit = 1u16 << n;
                if OWNED_DIGITS.load(Ordering::SeqCst) & bit != 0 {
                    if !pressed {
                        OWNED_DIGITS.fetch_and(!bit, Ordering::SeqCst);
                    }
                    return LRESULT(1);
                }
                if !pressed {
                    return unsafe { CallNextHookEx(None, code, wp, lp) };
                }
            }
        }
        let mode = HELPER_MODE.load(Ordering::SeqCst);
        if mode & MODE_LONE_WIN == 0 {
            let injected = info.flags.0 & LLKHF_INJECTED.0 != 0;
            // Digits-only: Windows saw the Win press, so it knows whether Win is down. A digit while this hook
            // thinks Win is held but Windows does not is a release this hook never saw (lock screen): forget it.
            let held = WIN_DOWN.load(Ordering::SeqCst);
            if pressed && !injected && held != 0 && digit(info.vkCode).is_some() && unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(held as i32) } >= 0 {
                WIN_DOWN.store(0, Ordering::SeqCst);
                WIN_DIGITS.store(false, Ordering::SeqCst);
            }
            let before = (WIN_DOWN.load(Ordering::SeqCst), WIN_DIGITS.load(Ordering::SeqCst));
            let (down, used, verdict) = digits_only(before.0, before.1, info.vkCode, pressed, injected, || !modifier_held() && can_take_over());
            // Build 129: this mode logged nothing, so a stuck Win after an unlock left no trace (2026-12-13).
            if recently_unlocked() || (is_win && !injected) && before.0 != down {
                wlog(format!(
                    "key {:#04x} {} {} (digits mode) state {:#x}/{} -> {:?} -> {:#x}/{}; held badge {}; Win per Windows: {}",
                    info.vkCode,
                    if pressed { "down" } else { "up" },
                    if injected { "injected" } else { "physical" },
                    before.0,
                    before.1,
                    verdict,
                    down,
                    used,
                    WIN_HELD.load(Ordering::SeqCst),
                    async_win()
                ));
            }
            WIN_DOWN.store(down, Ordering::SeqCst);
            WIN_DIGITS.store(used, Ordering::SeqCst);
            match verdict {
                Verdict::Digit(n) => {
                    OWNED_DIGITS.fetch_or(1 << n, Ordering::SeqCst);
                    let tid = TARGET_THREAD.load(Ordering::SeqCst);
                    let _ = unsafe { PostThreadMessageW(tid, WM_DIGIT, WPARAM(n as usize), LPARAM(0)) };
                    return LRESULT(1);
                }
                // Injected from inside the hook, before the release goes on: Windows sees Win, mask, Win up.
                Verdict::MaskRelease => {
                    let _ = send(&[(VK_MASK, 0, false, false), (VK_MASK, 0, true, false)]);
                }
                // Win held to look at the badges: masked the same way, Start stays closed. A quick tap still opens it.
                Verdict::Pass if held_long => {
                    let _ = send(&[(VK_MASK, 0, false, false), (VK_MASK, 0, true, false)]);
                }
                _ => {}
            }
            return unsafe { CallNextHookEx(None, code, wp, lp) };
        }
        let state = WinKey { down: WIN_DOWN.load(Ordering::SeqCst), chord: WIN_CHORD.load(Ordering::SeqCst), used: WIN_DIGITS.load(Ordering::SeqCst) };
        // Only a fresh Win press asks whether the hook may take over (the checks open a process handle).
        let fresh = info.flags.0 & LLKHF_INJECTED.0 == 0 && is_win && pressed && state.down == 0;
        // Ctrl / Shift / Alt already held: a chord for another program (Wispr Flow's hold-to-talk is Ctrl+Win, Richard
        // 2026-12-13: « wisprflow mic isnt picking up »). Holding the Win press back hid it from that program's own
        // hook, so the chord never happened. Windows (and everyone else) gets it at once.
        let take_over = fresh && !modifier_held() && can_take_over();
        if take_over {
            FG_AT_WIN_DOWN.store(unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize, Ordering::SeqCst);
        }
        let (next, verdict) = state.event(info.vkCode, pressed, info.flags.0, info.dwExtraInfo, take_over);
        if is_win || info.vkCode == VK_L || verdict != Verdict::Pass || recently_unlocked() {
            wlog(format!(
                "key {:#04x} {} {}{} state {:#x}/{} -> {:?} -> {:#x}/{}",
                info.vkCode,
                if pressed { "down" } else { "up" },
                if info.flags.0 & LLKHF_INJECTED.0 != 0 { "injected" } else { "physical" },
                if info.dwExtraInfo == OWN_INPUT { " (ours)" } else { "" },
                state.down,
                state.chord,
                verdict,
                next.down,
                next.chord
            ));
        }
        WIN_DOWN.store(next.down, Ordering::SeqCst);
        WIN_CHORD.store(next.chord, Ordering::SeqCst);
        WIN_DIGITS.store(next.used, Ordering::SeqCst);
        #[cfg(debug_assertions)]
        if is_win || verdict != Verdict::Pass {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("lucent-winkey-probe.log")) {
                let fg = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize;
                let _ = writeln!(f, "{:?} helper vk {:#x} down {pressed} fresh {fresh} take_over {take_over} fg {fg:#x} -> {verdict:?}", std::time::SystemTime::now(), info.vkCode);
            }
        }
        match verdict {
            Verdict::Pass => {}
            Verdict::Swallow => return LRESULT(1),
            // Injected from inside the hook, so Windows has the Win press before this key; the injected
            // event comes back through this hook flagged LLKHF_INJECTED and passes.
            Verdict::ReplayWin => {
                    let _ = send(&[(state.down as u16, 0, false, true)]);
                }
            // Held long: a look, not a tap. Windows never had the press, so swallowing it opens nothing.
            Verdict::Toggle if held_long => return LRESULT(1),
            Verdict::Toggle => {
                // Another window took the foreground while Win was held (a program launched by a shortcut this hook
                // never saw, e.g. PowerToys' Win+E): not a lone press. Swallowed, Windows never had the press.
                let fg = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize;
                if fg != FG_AT_WIN_DOWN.load(Ordering::SeqCst) {
                    return LRESULT(1);
                }
                // Never block here: a posted message to the dock process, which does the work on a short thread.
                let tid = TARGET_THREAD.load(Ordering::SeqCst);
                let _ = unsafe { PostThreadMessageW(tid, WM_OPEN_SEARCH, WPARAM(0), LPARAM(0)) };
                return LRESULT(1);
            }
            Verdict::MaskRelease => {}
            Verdict::Digit(n) => {
                // Shift / Ctrl / Alt held (Shift+Win+1 = new instance…), or Win+digit turned off: Windows' shortcut,
                // replayed as such.
                if modifier_held() || mode & MODE_DIGITS == 0 {
                    WIN_CHORD.store(true, Ordering::SeqCst);
                    send(&[(state.down as u16, 0, false, true)]);
                } else {
                    OWNED_DIGITS.fetch_or(1 << n, Ordering::SeqCst);
                    let tid = TARGET_THREAD.load(Ordering::SeqCst);
                    let _ = unsafe { PostThreadMessageW(tid, WM_DIGIT, WPARAM(n as usize), LPARAM(0)) };
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// Not over a fullscreen app (the dock is hidden there, `SW_HIDE`: Start as usual), and only when our replayed
/// Win press can reach the foreground window (UIPI drops input into an elevated one).
fn can_take_over() -> bool {
    let dock = HWND(DOCK.load(Ordering::SeqCst) as *mut core::ffi::c_void);
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(dock) }.as_bool()
        && !native_start_open()
        && foreground_accepts_input()
}

/// Windows' own Start (opened by a Win press over a fullscreen app, which also brings the dock back) is in front:
/// that press belongs to Windows, which closes Start, so both menus never show at once.
fn native_start_open() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(process);
        ok && is_start_host(&String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Windows 11 Start shows as SearchHost (its search box), Windows 10 as StartMenuExperienceHost.
fn is_start_host(path: &str) -> bool {
    let exe = path.rsplit('\\').next().unwrap_or(path).to_ascii_lowercase();
    exe == "searchhost.exe" || exe == "startmenuexperiencehost.exe"
}

#[cfg(test)]
mod start_host_tests {
    #[test]
    fn start_hosts() {
        assert!(super::is_start_host(r"C:\Windows\SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\SearchHost.exe"));
        assert!(super::is_start_host(r"C:\Windows\SystemApps\X\StartMenuExperienceHost.exe"));
        assert!(!super::is_start_host(r"C:\Program Files\Roblox\RobloxPlayerBeta.exe"));
    }
}

fn foreground_accepts_input() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe fn elevated(process: HANDLE) -> Option<bool> {
        let mut token = HANDLE::default();
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.ok()?;
        let mut info = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = unsafe { GetTokenInformation(token, TokenElevation, Some(&mut info as *mut _ as _), size_of::<TOKEN_ELEVATION>() as u32, &mut len) };
        let _ = unsafe { CloseHandle(token) };
        ok.ok().map(|_| info.TokenIsElevated != 0)
    }
    unsafe {
        if elevated(GetCurrentProcess()) == Some(true) {
            return true;
        }
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return true; // desktop / Start transition: nothing above us
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        // An elevated process's token cannot be opened from a normal one: that is the answer too.
        let answer = elevated(process) == Some(false);
        let _ = CloseHandle(process);
        answer
    }
}

/// Whether the keyboard goes to the normal desktop: false on the lock screen and the UAC prompt (the secure
/// desktop, which a user process cannot even open).
pub fn input_desktop_is_default() -> bool {
    use windows::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME};
    unsafe {
        let Ok(desk) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) else { return false };
        let mut name = [0u16; 64];
        let ok = GetUserObjectInformationW(windows::Win32::Foundation::HANDLE(desk.0), UOI_NAME, Some(name.as_mut_ptr() as *mut _), (name.len() * 2) as u32, None).is_ok();
        let _ = CloseDesktop(desk);
        ok && super::from_wide(&name).eq_ignore_ascii_case("Default")
    }
}

/// Richard, 2026-12-12: « win key keeps being pressed down when unlocking windows, it feels stuck ». Win+L: the Win
/// press and L go down here, then the lock screen takes the keyboard, so the Win *release* never reaches this hook
/// nor the normal desktop. The hook kept thinking Win was held (Win+digit took digits, the badges stayed up) and,
/// with the lone-Win menu on, Windows kept the Win press this hook had replayed, so letters became Win shortcuts.
/// Back on the desktop: forget the press, drop the badges, and release any Win key Windows still thinks is down
/// (a masking tap first, so Start does not open).
fn unlocked() {
    UNLOCKED_AT.store(now_ms(), Ordering::SeqCst);
    PHYS_WIN_SINCE_UNLOCK.store(false, Ordering::SeqCst);
    forget_win("unlock");
    // Build 110 (Richard, 2026-12-13: still stuck on 109): an injected release is dropped while the lock screen
    // still has the keyboard, so for 10 s Windows' own key state is checked every 500 ms and Win released whenever it
    // still shows down, unless he has pressed Win himself since the unlock.
    let epoch = UNLOCK_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = std::thread::Builder::new().name("lucent-winkey-unlock2".into()).spawn(move || {
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if UNLOCK_GEN.load(Ordering::SeqCst) != epoch {
                return;
            }
            if PHYS_WIN_SINCE_UNLOCK.load(Ordering::SeqCst) {
                wlog("unlock watch ends: he pressed Win himself".into());
                return;
            }
            if input_desktop_is_default() && (async_down(VK_LWIN) || async_down(VK_RWIN) || WIN_DOWN.load(Ordering::SeqCst) != 0) {
                forget_win("still down after unlock");
            }
        }
        wlog(format!("10 s after unlock: Win down per Windows: {}", async_win()));
    });
}

static UNLOCKED_AT: AtomicU64 = AtomicU64::new(0);
static UNLOCK_GEN: AtomicU64 = AtomicU64::new(0);
static PHYS_WIN_SINCE_UNLOCK: AtomicBool = AtomicBool::new(false);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The first 15 s after an unlock: every key is logged.
fn recently_unlocked() -> bool {
    now_ms().saturating_sub(UNLOCKED_AT.load(Ordering::SeqCst)) < 15_000
}

fn async_down(vk: u32) -> bool {
    (unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk as i32) }) < 0
}

fn async_win() -> String {
    format!("L {} R {}", async_down(VK_LWIN), async_down(VK_RWIN))
}

// ------------------------------------------------------------------------------------------------ winkey.log
// Build 110 diagnostic: the helper's own log, %APPDATA%\herzbar\winkey.log. The hook only pushes a line to a buffer
// (a low-level hook must answer fast); a thread writes out what came within 300 ms of the first line, and sleeps
// while there is none.

static WLOG: OnceCell<std::sync::mpsc::SyncSender<String>> = OnceCell::new();

fn wlog(text: String) {
    // Never waits: past 2000 unwritten lines the rest is dropped.
    if let Some(log) = WLOG.get() {
        let _ = log.try_send(format!("{} {text}", chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ")));
    }
}

fn wlog_start() {
    let (log, lines) = std::sync::mpsc::sync_channel::<String>(2000);
    let _ = WLOG.set(log);
    let _ = std::thread::Builder::new().name("lucent-winkey-log".into()).spawn(move || {
        use std::io::Write;
        let path = crate::storage::db::data_dir().join("winkey.log");
        while let Ok(first) = lines.recv() {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 2 << 20);
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(!big).write(true).truncate(big).open(&path) {
                for l in std::iter::once(first).chain(lines.try_iter()) {
                    let _ = writeln!(f, "{l}");
                }
            }
        }
    });
}

const VK_L: u32 = 0x4C;

/// Win held as far as this hook or Windows knows.
fn win_down_anywhere() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    WIN_DOWN.load(Ordering::SeqCst) != 0 || [VK_LWIN, VK_RWIN].iter().any(|&vk| unsafe { GetAsyncKeyState(vk as i32) } < 0)
}

static SESSION_HOOK_TID: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn session_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{DefWindowProcW, PostThreadMessageW, WM_WTSSESSION_CHANGE, WTS_SESSION_LOGON, WTS_SESSION_UNLOCK};
    if msg == WM_WTSSESSION_CHANGE {
        wlog(format!("session event {} ({})", wp.0, match wp.0 as u32 { 7 => "lock", 8 => "unlock", 5 => "logon", 1 => "console connect", 2 => "console disconnect", _ => "other" }));
    }
    if msg == WM_WTSSESSION_CHANGE && (wp.0 as u32 == WTS_SESSION_UNLOCK || wp.0 as u32 == WTS_SESSION_LOGON) {
        let _ = unsafe { PostThreadMessageW(SESSION_HOOK_TID.load(Ordering::SeqCst), WM_UNLOCKED, WPARAM(1), LPARAM(0)) };
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// A hidden window on its own thread that hears Windows' session unlock and tells the hook thread.
fn session_events(hook_tid: u32) {
    SESSION_HOOK_TID.store(hook_tid, Ordering::SeqCst);
    let _ = std::thread::Builder::new().name("lucent-winkey-session".into()).spawn(|| unsafe {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification};
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DispatchMessageW, GetMessageW, MSG, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW};
        use windows::core::w;
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSW { lpfnWndProc: Some(session_proc), hInstance: instance.into(), lpszClassName: w!("LucentWinkeySession"), ..Default::default() };
        RegisterClassW(&class);
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("LucentWinkeySession"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(instance.into()), None) else { return };
        if let Err(e) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
            wlog(format!("session events unavailable: {e}"));
            return;
        }
        wlog("session events registered".into());
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
}

/// Forget any Win press and make sure Windows has none down: a masking tap first, so the release opens no Start.
fn forget_win(why: &str) {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW;
    let before = async_win();
    WIN_DOWN.store(0, Ordering::SeqCst);
    WIN_CHORD.store(false, Ordering::SeqCst);
    WIN_DIGITS.store(false, Ordering::SeqCst);
    OWNED_DIGITS.store(0, Ordering::SeqCst);
    if WIN_HELD.swap(false, Ordering::SeqCst) {
        let tid = TARGET_THREAD.load(Ordering::SeqCst);
        let _ = unsafe { PostThreadMessageW(tid, WM_WIN_HELD, WPARAM(0), LPARAM(0)) };
    }
    // The left Win up always (an up for a key Windows thinks is up does nothing; Windows' key state can be stale
    // here), the right one when Windows has it down.
    let mut keys = vec![(VK_MASK, 0, false, false), (VK_MASK, 0, true, false), (VK_LWIN as u16, 0, true, true)];
    if unsafe { GetAsyncKeyState(VK_RWIN as i32) } < 0 {
        keys.push((VK_RWIN as u16, 0, true, true));
    }
    let sent = send(&keys);
    std::thread::sleep(std::time::Duration::from_millis(60));
    wlog(format!("release ({why}): Win down per Windows before {before}, after {}; {sent} of {} injected events accepted, input desktop Default: {}", async_win(), keys.len(), input_desktop_is_default()));
}

fn send(keys: &[(u16, u16, bool, bool)]) -> u32 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY};
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&(vk, scan, up, ext)| {
            let mut flags = KEYBD_EVENT_FLAGS(0);
            if up {
                flags |= KEYEVENTF_KEYUP;
            }
            if ext {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: OWN_INPUT } },
            }
        })
        .collect();
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32)
    }
}

/// Give `hwnd` the keyboard: an unassigned key tap first (Windows lets the sender of the last input take the
/// foreground), then SetForegroundWindow. The lone Win key and Alt+Space use it for the dock.
pub fn take_foreground(hwnd: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    send(&[(VK_MASK, 0, false, false), (VK_MASK, 0, true, false)]);
    unsafe {
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Off the hook thread, after a lone Win press-and-release that Windows never saw: the dock takes the foreground
/// and its menu toggles.
fn open_search() {
    let Some(app) = APP.get() else { return };
    // Richard, 2026-12-12: « when I click the Windows menu it shows in the main monitor, not the one the cursor is
    // on ». The dock on the cursor's screen takes the keyboard, and only that dock opens its menu (`target`).
    let target = super::window_manager::dock_under_cursor(app);
    match &target {
        Some((_, hwnd)) => take_foreground(*hwnd),
        None => {
            let dock = DOCK.load(Ordering::SeqCst);
            if dock != 0 {
                take_foreground(HWND(dock as *mut core::ffi::c_void));
            }
        }
    }
    let press = PRESSES.fetch_add(1, Ordering::SeqCst) + 1;
    crate::diagnostics::action("winkey", "Win key: Herzbar menu toggled");
    let target = target.map_or_else(|| "dock".to_string(), |(label, _)| label);
    let _ = app.emit("winkey:press", serde_json::json!({ "press": press, "target": target }));
    std::thread::sleep(ANSWER_WAIT);
    if ANSWERED.load(Ordering::SeqCst) < press {
        // Nothing on screen takes the key (with the taskbar hidden, the PC had no Start at all): Windows gets it back
        // until the dock asks for it again, and Start opens for this press (Ctrl+Esc, injected, so no hook holds it).
        super::exit_log("the dock did not answer the Windows key: Start handed back to Windows");
        set_enabled(app, None);
        send(&[(VK_CONTROL, 0, false, false), (VK_ESCAPE, 0, false, false), (VK_ESCAPE, 0, true, false), (VK_CONTROL, 0, true, false)]);
    }
}

/// Helper: digits (bit n = vk '0' + n) whose press the hook swallowed for Win+N, until their release.
static OWNED_DIGITS: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

/// Shift, Ctrl or Alt physically held: a Win+digit chord with one of them belongs to Windows.
fn modifier_held() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL as CTRL, VK_MENU, VK_SHIFT};
    [VK_SHIFT, CTRL, VK_MENU].iter().any(|vk| unsafe { GetAsyncKeyState(vk.0 as i32) } as u16 & 0x8000 != 0)
}

/// Off the hook thread, after Win+digit: the dock process sends the last input (so Windows lets it bring the
/// app's window forward), then the dock page opens or focuses its Nth app (`winkey:digit`).
fn open_nth(n: u8) {
    send(&[(VK_MASK, 0, false, false), (VK_MASK, 0, true, false)]);
    let Some(app) = APP.get() else { return };
    crate::diagnostics::action("winkey", "Win+digit: dock app");
    let _ = app.emit_to("dock", "winkey:digit", if n == 0 { 10 } else { n });
}

/// The dock page handled press `press` (`winkey_ack`).
/// Bug report: helper started, lone Win presses handed to the dock page and the last one it answered. The key state
/// itself (`WIN_DOWN` / `WIN_CHORD`) lives in the helper process.
pub fn diagnostics() -> serde_json::Value {
    serde_json::json!({ "helperRunning": HOOK_THREAD.load(Ordering::SeqCst) != 0, "presses": PRESSES.load(Ordering::SeqCst), "answered": ANSWERED.load(Ordering::SeqCst) })
}

pub fn answered(press: u64) {
    ANSWERED.fetch_max(press, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;
    use Verdict::*;

    const A: u32 = 0x41;
    const E: u32 = 0x45;
    const S: u32 = 0x53;
    const SHIFT: u32 = 0xA0;

    /// Events through one machine (`take_over` always granted); the state is kept across calls.
    fn run_from(s: &mut WinKey, events: &[(u32, bool)]) -> Vec<Verdict> {
        events
            .iter()
            .map(|&(vk, down)| {
                let (next, v) = s.key(vk, down, true);
                *s = next;
                v
            })
            .collect()
    }

    fn run(events: &[(u32, bool)]) -> Vec<Verdict> {
        run_from(&mut WinKey::default(), events)
    }

    #[test]
    fn a_tap_toggles_and_windows_never_sees_it() {
        assert_eq!(run(&[(VK_LWIN, true), (VK_LWIN, false)]), [Swallow, Toggle]);
        assert_eq!(run(&[(VK_RWIN, true), (VK_RWIN, false)]), [Swallow, Toggle]);
        // Press 1 opens, press 2 closes, press 3 opens: every tap is a toggle, never a pass to Windows Start.
        let mut s = WinKey::default();
        let taps = run_from(&mut s, &[(VK_LWIN, true), (VK_LWIN, false), (VK_LWIN, true), (VK_LWIN, false), (VK_LWIN, true), (VK_LWIN, false)]);
        assert_eq!(taps, [Swallow, Toggle, Swallow, Toggle, Swallow, Toggle]);
        assert_eq!(s, WinKey::default());
    }

    #[test]
    fn auto_repeat_never_resets_the_chord() {
        assert_eq!(run(&[(VK_RWIN, true), (VK_RWIN, true), (VK_RWIN, true), (VK_RWIN, false)]), [Swallow, Swallow, Swallow, Toggle]);
        // Win held, E, then Win repeats: still a chord, so the release goes to Windows (no toggle).
        assert_eq!(run(&[(VK_LWIN, true), (E, true), (E, false), (VK_LWIN, true), (VK_LWIN, true), (VK_LWIN, false)]), [Swallow, ReplayWin, Pass, Pass, Pass, Pass]);
    }

    #[test]
    fn win_digit_opens_the_nth_app_and_never_reaches_windows() {
        const ONE: u32 = 0x31;
        const ZERO: u32 = 0x30;
        const E: u32 = 0x45;
        // Win+1, release: the Win release is swallowed too (no menu toggle, no Start). Digit releases pass the state
        // machine: the hook swallows the ones whose press it took (`OWNED_DIGITS`).
        assert_eq!(run(&[(VK_LWIN, true), (ONE, true), (ONE, false), (VK_LWIN, false)]), [Swallow, Digit(1), Pass, Swallow]);
        // Win held: 1 then 0 (the 10th app); release order does not matter.
        assert_eq!(run(&[(VK_LWIN, true), (ONE, true), (ZERO, true), (VK_LWIN, false), (ONE, false)]), [Swallow, Digit(1), Digit(0), Swallow, Pass]);
        // A shortcut after a digit still reaches Windows with its Win press.
        assert_eq!(run(&[(VK_LWIN, true), (ONE, true), (E, true), (E, false), (VK_LWIN, false)]), [Swallow, Digit(1), ReplayWin, Pass, Pass]);
        // Not taken over (setting off, fullscreen, elevated window): Windows keeps Win+1.
        let mut s = WinKey::default();
        let out: Vec<Verdict> = [(VK_LWIN, true), (ONE, true)].iter().map(|&(vk, p)| { let (n, v) = s.key(vk, p, false); s = n; v }).collect();
        assert_eq!(out, [Pass, Pass]);
    }

    #[test]
    fn digits_only_mode_takes_the_digit_and_masks_the_win_release() {
        const ONE: u32 = 0x31;
        let feed = |keys: &[(u32, bool)], take: bool| {
            let (mut down, mut used) = (0, false);
            keys.iter()
                .map(|&(vk, p)| {
                    let (d, u, v) = super::digits_only(down, used, vk, p, false, || take);
                    (down, used) = (d, u);
                    v
                })
                .collect::<Vec<_>>()
        };
        // A lone Win press is Windows' (Start opens as usual).
        assert_eq!(feed(&[(VK_LWIN, true), (VK_LWIN, false)], true), [Pass, Pass]);
        // Win+1: Win passes, the digit is taken, the release is masked so Start stays shut.
        assert_eq!(feed(&[(VK_LWIN, true), (ONE, true), (ONE, false), (VK_LWIN, false)], true), [Pass, Digit(1), Pass, MaskRelease]);
        // Win+E and a digit the hook may not take (modifier, fullscreen, elevated): all Windows'.
        assert_eq!(feed(&[(VK_LWIN, true), (E, true), (E, false), (VK_LWIN, false)], true), [Pass, Pass, Pass, Pass]);
        assert_eq!(feed(&[(VK_LWIN, true), (ONE, true), (VK_LWIN, false)], false), [Pass, Pass, Pass]);
        // A digit without Win is the app's.
        assert_eq!(feed(&[(ONE, true), (ONE, false)], true), [Pass, Pass]);
    }

    #[test]
    fn chords_replay_the_win_press_once_then_pass() {
        // Win+E, Win released last or first.
        assert_eq!(run(&[(VK_LWIN, true), (E, true), (E, false), (VK_LWIN, false)]), [Swallow, ReplayWin, Pass, Pass]);
        assert_eq!(run(&[(VK_LWIN, true), (E, true), (VK_LWIN, false), (E, false)]), [Swallow, ReplayWin, Pass, Pass]);
        // Win+Shift+S: the first other key replays Win, the rest pass.
        assert_eq!(run(&[(VK_LWIN, true), (SHIFT, true), (S, true), (S, false), (SHIFT, false), (VK_LWIN, false)]), [Swallow, ReplayWin, Pass, Pass, Pass, Pass]);
        // Shift held first, then Win+S (Win+Shift+S the other way round) and Ctrl+Win alone: Win is still ours.
        assert_eq!(run(&[(SHIFT, true), (VK_LWIN, true), (S, true), (S, false), (VK_LWIN, false), (SHIFT, false)]), [Pass, Swallow, ReplayWin, Pass, Pass, Pass]);
        // Both Win keys at once.
        assert_eq!(run(&[(VK_LWIN, true), (VK_RWIN, true), (VK_RWIN, false), (VK_LWIN, false)]), [Swallow, ReplayWin, Pass, Pass]);
        // A chord then a tap: the next press starts clean.
        assert_eq!(run(&[(VK_LWIN, true), (A, true), (A, false), (VK_LWIN, false), (VK_LWIN, true), (VK_LWIN, false)])[4..], [Swallow, Toggle]);
    }

    #[test]
    fn without_take_over_the_whole_press_is_windows() {
        let mut s = WinKey::default();
        let (s1, v1) = s.key(VK_LWIN, true, false);
        // `take_over` is only read on a fresh press: the repeat and the release follow the first answer.
        let (s2, v2) = s1.key(VK_LWIN, true, true);
        let (s3, v3) = s2.key(E, true, true);
        let (s4, v4) = s3.key(VK_LWIN, false, true);
        s = s4;
        assert_eq!([v1, v2, v3, v4], [Pass; 4]);
        assert_eq!(s, WinKey::default());
    }

    #[test]
    fn stray_events_are_untouched() {
        // Keys typed without Win, a key released while Win is held, a stray Win release.
        assert_eq!(run(&[(A, true), (A, false), (VK_LWIN, false)]), [Pass; 3]);
        assert_eq!(run(&[(A, true), (VK_LWIN, true), (A, false), (VK_LWIN, false)]), [Pass, Swallow, Pass, Toggle]);
    }

    #[test]
    fn injected_events_are_not_fed_to_the_machine() {
        use windows::Win32::UI::WindowsAndMessaging::LLKHF_INJECTED;
        // Our own replayed Win press (and the VK_MASK tap) cannot turn a held-back press into a chord.
        let feed = |s: &mut WinKey, vk: u32, down: bool, flags: u32| -> Verdict {
            let (next, v) = s.event(vk, down, flags, if vk == E { 0 } else { OWN_INPUT }, true);
            *s = next;
            v
        };
        let mut s = WinKey::default();
        assert_eq!(feed(&mut s, VK_LWIN, true, 0), Swallow);
        assert_eq!(feed(&mut s, VK_MASK as u32, true, LLKHF_INJECTED.0), Pass);
        assert_eq!(feed(&mut s, VK_LWIN, true, LLKHF_INJECTED.0), Pass);
        assert_eq!(s, WinKey { down: VK_LWIN, chord: false, used: false });
        assert_eq!(feed(&mut s, VK_LWIN, false, 0), Toggle);
        // Win+E with the replayed Win press coming back through the hook.
        assert_eq!(feed(&mut s, VK_LWIN, true, 0), Swallow);
        assert_eq!(feed(&mut s, E, true, 0), ReplayWin);
        assert_eq!(feed(&mut s, VK_LWIN, true, LLKHF_INJECTED.0), Pass);
        assert_eq!(feed(&mut s, VK_LWIN, false, 0), Pass);
    }

    #[test]
    fn another_programs_shortcut_on_a_held_win_never_opens_the_menu() {
        use windows::Win32::UI::WindowsAndMessaging::LLKHF_INJECTED;
        // PowerToys remaps Win+E: its hook swallows E before ours, then injects its own keys (not ours).
        let mut s = WinKey::default();
        let (n, v) = s.event(VK_LWIN, true, 0, 0, true);
        assert_eq!(v, Swallow);
        s = n;
        let (n, v) = s.event(0xFF, true, LLKHF_INJECTED.0, 0x1234, true);
        assert_eq!(v, Pass);
        s = n;
        assert!(s.used);
        let (n, v) = s.event(VK_LWIN, false, 0, 0, true);
        assert_eq!(v, Swallow, "the release is not a lone press");
        assert_eq!(n, WinKey::default());
        // Our own injected tap does not count.
        let (n, _) = WinKey::default().event(VK_LWIN, true, 0, 0, true);
        let (n, _) = n.event(VK_MASK as u32, true, LLKHF_INJECTED.0, OWN_INPUT, true);
        assert_eq!(n.event(VK_LWIN, false, 0, 0, true).1, Toggle);
    }

    #[test]
    fn a_long_win_hold_is_a_look_not_a_tap() {
        assert!(!super::long_hold(1_000, 1_449));
        assert!(super::long_hold(1_000, 1_450));
        // The tick count wraps.
        assert!(super::long_hold(u32::MAX - 100, 400));
        assert!(!super::long_hold(u32::MAX - 100, 200));
    }
}
