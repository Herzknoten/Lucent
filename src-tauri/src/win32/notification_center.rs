//! The bar's bell: Windows' own notification panel, opened and closed like the taskbar's clock does it.
//!
//! The panel closes by itself as soon as something else is clicked, the bell included: a click that has just closed it
//! must not open it again, so the moment it left the front is kept (`on_foreground`, `on_own_window`).

use super::apps_enum;
use super::window_manager::class_name;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible};
use windows::core::{PCWSTR, w};

static IN_FRONT: AtomicBool = AtomicBool::new(false);
static LEFT_AT: AtomicU64 = AtomicU64::new(0);

/// From the press on the bell (the panel leaves the front) to the click it ends in.
const PRESS_MS: u64 = 800;
/// How long Windows gets to show the panel before the other way is tried.
const SHOW_MS: u64 = 2500;

#[derive(Debug, PartialEq)]
enum Step {
    Close,
    /// This click already closed it.
    Leave,
    Open,
}

fn step(in_front: bool, now: u64, left_at: u64) -> Step {
    if in_front {
        Step::Close
    } else if left_at != 0 && now.saturating_sub(left_at) < PRESS_MS {
        Step::Leave
    } else {
        Step::Open
    }
}

fn is_panel_host(class: &str, exe: &str) -> bool {
    class == "Windows.UI.Core.CoreWindow" && exe.rsplit('\\').next().is_some_and(|f| f.eq_ignore_ascii_case("ShellExperienceHost.exe"))
}

fn is_panel(hwnd: HWND) -> bool {
    // The class first: it is cheap, and rules out nearly every window.
    let class = class_name(hwnd);
    if class != "Windows.UI.Core.CoreWindow" {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    apps_enum::process_image_path(pid).is_some_and(|exe| is_panel_host(&class, &exe))
}

/// Another program's window came to the front (the sentinel's hook).
pub fn on_foreground(hwnd: HWND) {
    if is_panel(hwnd) {
        IN_FRONT.store(true, Ordering::SeqCst);
    } else {
        on_own_window();
    }
}

/// One of Herzbar's own windows did (the hook does not report those).
pub fn on_own_window() {
    if IN_FRONT.swap(false, Ordering::SeqCst) {
        LEFT_AT.store(unsafe { GetTickCount64() }, Ordering::SeqCst);
    }
}

/// Opens the panel, or closes it when it is open. Waits until something shows: not for the main thread.
pub fn toggle(keys: impl Fn() -> Result<(), String>) -> Result<(), String> {
    let front = unsafe { GetForegroundWindow() };
    match step(is_panel(front), unsafe { GetTickCount64() }, LEFT_AT.swap(0, Ordering::SeqCst)) {
        Step::Close => keys(),
        Step::Leave => Ok(()),
        Step::Open => {
            let asked = apps_enum::shell_open("ms-actioncenter:", None);
            // Win+N closes a panel that is there: never sent over one that is late or did not take the front.
            if asked.is_ok() && (came_up(front) || showing()) {
                return Ok(());
            }
            // With the taskbar hidden, some of Windows' panels do not answer their address: Win+N, as from the keyboard.
            super::exit_log("notifications: nothing came up from ms-actioncenter:, trying Win+N");
            keys()?;
            if !came_up(front) && !showing() {
                super::exit_log("notifications: nothing came up from Win+N either");
            }
            Ok(())
        }
    }
}

/// The panel is on some screen, in front or not.
fn showing() -> bool {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    let mut last = None;
    // Top-level windows of that class, one after the other (a few dozen at most; the bound is for a list that changes).
    for _ in 0..200 {
        let Ok(hwnd) = (unsafe { FindWindowExW(None, last, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null()) }) else { return false };
        let mut cloaked = 0u32;
        let _ = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as _, 4) };
        if cloaked == 0 && unsafe { IsWindowVisible(hwnd) }.as_bool() && is_panel(hwnd) {
            return true;
        }
        last = Some(hwnd);
    }
    false
}

/// Something else came to the front within `SHOW_MS`.
fn came_up(before: HWND) -> bool {
    for _ in 0..SHOW_MS / 50 {
        std::thread::sleep(Duration::from_millis(50));
        let now = unsafe { GetForegroundWindow() };
        if !now.is_invalid() && now != before {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_click_that_closed_the_panel_does_not_reopen_it() {
        assert_eq!(step(false, 10_000, 0), Step::Open);
        assert_eq!(step(true, 10_000, 0), Step::Close);
        assert_eq!(step(false, 10_000, 9_880), Step::Leave);
        // Closed a while ago by a click elsewhere.
        assert_eq!(step(false, 10_000, 9_000), Step::Open);
    }

    #[test]
    fn only_the_notification_host_counts() {
        let host = r"C:\Windows\SystemApps\ShellExperienceHost_cw5n1h2txyewy\ShellExperienceHost.exe";
        assert!(is_panel_host("Windows.UI.Core.CoreWindow", host));
        assert!(!is_panel_host("Windows.UI.Core.CoreWindow", r"C:\Windows\SystemApps\X\SearchHost.exe"));
        assert!(!is_panel_host("Chrome_WidgetWin_1", host));
    }

    /// Which way opens the panel on this PC, with the taskbar as Herzbar left it. Opens and closes it twice.
    #[test]
    #[ignore = "opens Windows' notification panel for a moment"]
    fn live_the_panel_opens() {
        let win_n = || crate::commands::win_combo(0x4E);
        let mut opened = 0;
        for (name, open) in [("ms-actioncenter:", None), ("Win+N", Some(win_n))] {
            let before = unsafe { GetForegroundWindow() };
            match open {
                None => apps_enum::shell_open("ms-actioncenter:", None).unwrap(),
                Some(keys) => keys().unwrap(),
            }
            let came = came_up(before);
            std::thread::sleep(Duration::from_millis(500));
            let now = unsafe { GetForegroundWindow() };
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(now, Some(&mut pid)) };
            let exe = apps_enum::process_image_path(pid).unwrap_or_default();
            println!("{name}: came up {came}, class {}, host {}, known as the panel {}, showing {}", class_name(now), exe.rsplit('\\').next().unwrap_or(""), is_panel(now), showing());
            if is_panel(now) {
                opened += 1;
                win_n().unwrap();
                std::thread::sleep(Duration::from_millis(900));
                println!("  closed again by Win+N: {}", !is_panel(unsafe { GetForegroundWindow() }));
            }
        }
        assert!(opened > 0, "neither way showed the panel");
    }
}
