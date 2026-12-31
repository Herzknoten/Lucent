pub mod app_search;
pub mod appbar;
pub mod backdrop;
pub mod bluetooth;
pub mod calls;
pub mod mic_watch;
pub mod win_layouts;
pub mod setup_layouts;
pub mod zoom_ctl;
pub mod camera_access;
pub mod camera_watch;
pub mod brightness;
pub mod desktop_icons;
pub mod desktops;
pub mod dell;
pub mod clipboard;
pub mod compositor;
pub mod apps_enum;
pub mod audio_viz;
pub mod audio;
pub mod av_mixer;
pub mod battery;
pub mod align_guides;
pub mod display_align;
pub mod displays;
pub mod dpapi;
pub mod dwm_guard;
pub mod drop_verbs;
pub mod bar_drop;
pub mod file_drag;
pub mod genie;
pub mod genie_funnel;
pub mod guardian;
pub mod keep_awake;
pub mod liner;
pub mod media_smtc;
pub mod memory;
pub mod microphone;
pub mod monitor_controls;
pub mod os;
pub mod notification_center;
pub mod power;
pub mod power_mode;
pub mod presence;
pub mod recent;
pub mod screen_time;
pub mod sentinel;
pub mod syncfit;
pub mod office_docs;
pub mod syncthing;
pub mod highlight;
pub mod tasks;
pub mod taskbar;
pub mod tray_icons;
pub mod tray_learn;
pub mod tray_live;
pub mod uninstall;
pub mod usb;
pub mod window_previews;
pub mod system_alerts;
pub mod telemetry;
pub mod thread_cpu;
pub mod tile;
pub mod window_manager;
pub mod wifi;
pub mod win_key;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::{BOOL, w};

/// Keeps the named mutex handle alive for the lifetime of the process.
pub struct SingleInstanceGuard(#[allow(dead_code)] HANDLE);

// The handle is only held, never used across threads.
unsafe impl Send for SingleInstanceGuard {}
unsafe impl Sync for SingleInstanceGuard {}

/// Acquire `Global\WinGlassSingleInstanceMutex`. Returns `None` when another instance owns it.
/// The name predates both renames and stays: an old WinGlass / WinGloss and Lucent must never run side by side.
pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    unsafe {
        let handle = CreateMutexW(None, true, w!("Global\\WinGlassSingleInstanceMutex")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return None;
        }
        Some(SingleInstanceGuard(handle))
    }
}

/// Why lucent is exiting, appended to `%APPDATA%\lucent\exit.log` (local only, capped at 64 KB):
/// a dock that disappears can then be told apart from a crash, a quit command or a session end.
pub fn exit_log(reason: &str) {
    use std::io::Write;
    let Some(dir) = std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join(crate::storage::db::APP_DIR)) else { return };
    let path = dir.join("exit.log");
    // Build 160: the full log is kept as exit.log.1 instead of deleted (a chatty call once erased the evidence of a
    // failed install an hour earlier).
    if std::fs::metadata(&path).map(|m| m.len() > 256 * 1024).unwrap_or(false) {
        let _ = std::fs::rename(&path, dir.join("exit.log.1"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} pid={} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), std::process::id(), reason.replace(|c: char| c.is_control(), " "));
    }
}

unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> BOOL {
    exit_log(&format!("console control event {ctrl_type}"));
    taskbar::restore();
    // FALSE: let the default handler terminate the process after we restored.
    BOOL(0)
}

/// Install every crash-path restore hook that does not depend on Tauri.
pub fn install_crash_guards() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        exit_log(&format!("panic on thread {}: {info}", thread.name().unwrap_or("?")));
        taskbar::restore();
        previous(info);
    }));
    unsafe {
        if let Err(err) = SetConsoleCtrlHandler(Some(console_ctrl_handler), true) {
            eprintln!("[lucent] SetConsoleCtrlHandler failed: {err}");
        }
    }
}

static EXIT_WATCHDOG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const EXIT_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

/// Called once the taskbar has been restored for exit: if WebView2 / COM teardown stalls, end the
/// process after `EXIT_GRACE` instead of lingering (a lingering lucent holds the single-instance
/// mutex and blocks the next launch). Safe because restoration already happened.
pub fn arm_exit_watchdog() {
    use std::sync::atomic::Ordering;
    if EXIT_WATCHDOG.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new().name("lucent-exit-watchdog".into()).spawn(|| {
        std::thread::sleep(EXIT_GRACE);
        taskbar::restore();
        unsafe {
            let _ = windows::Win32::System::Threading::TerminateProcess(windows::Win32::System::Threading::GetCurrentProcess(), 0);
        }
    });
}

/// Add/remove Herzbar from `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
fn set_run_entry(enabled: bool) -> Result<(), String> {
    let subkey = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let value_name = wide("herzbar");
    unsafe {
        if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let command = wide(&format!("\"{}\"", exe.display()));
            let err = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                windows::core::PCWSTR(subkey.as_ptr()),
                windows::core::PCWSTR(value_name.as_ptr()),
                REG_SZ.0,
                Some(command.as_ptr() as *const core::ffi::c_void),
                (command.len() * 2) as u32,
            );
            if err.is_err() {
                return Err(format!("RegSetKeyValueW failed: {err:?}"));
            }
        } else {
            let err = RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                windows::core::PCWSTR(subkey.as_ptr()),
                windows::core::PCWSTR(value_name.as_ptr()),
            );
            if err.is_err() && err != ERROR_FILE_NOT_FOUND {
                return Err(format!("RegDeleteKeyValueW failed: {err:?}"));
            }
        }
        // Pre-rename builds registered as "wingloss" / "winglass": drop them so an old exe never starts at sign-in next to us.
        for legacy in [w!("lucent"), w!("wingloss"), w!("winglass")] {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, windows::core::PCWSTR(subkey.as_ptr()), legacy);
        }
    }
    Ok(())
}

/// UTF-16, NUL-terminated.
const SIGN_IN_TASK: &str = "Herzbar at sign-in";

/// The task Windows runs when this user signs in. Pure: the XML for `exe` and `user` (DOMAIN\name).
pub fn sign_in_task_xml(exe: &str, user: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Starts Herzbar when you sign in. Turn it off in Herzbar's Settings (Launch at login).</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command></Exec></Actions>
</Task>"#,
        user = esc(user),
        exe = esc(exe),
    )
}

fn schtasks(args: &[&str]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("schtasks.exe").args(args).creation_flags(0x0800_0000).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().chars().take(160).collect())
    }
}

fn register_sign_in_task() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").map_err(|e| e.to_string())?);
    let xml = sign_in_task_xml(&exe.display().to_string(), &user);
    let path = std::env::temp_dir().join(format!("herzbar-sign-in-task-{}.xml", std::process::id()));
    // schtasks reads task XML as UTF-16 with its byte-order mark.
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    let result = schtasks(&["/Create", "/F", "/TN", SIGN_IN_TASK, "/XML", &path.display().to_string()]);
    let _ = std::fs::remove_file(&path);
    result
}

/// Start with Windows, or not (build 175). Windows runs the programs of the Run key one after another with a
/// 30 s wait on each; on Richard's Dell Herzbar's turn came 7 minutes after sign-in (2026-12-16). A sign-in task for
/// this user starts at once and needs no administrator rights. The Run entry stays only as the fallback when the
/// task cannot be registered. Slow (it runs schtasks): not on the main thread at startup.
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    if !enabled {
        let _ = schtasks(&["/Delete", "/F", "/TN", SIGN_IN_TASK]);
        return set_run_entry(false);
    }
    match register_sign_in_task() {
        Ok(()) => {
            exit_log("autostart: sign-in task registered, Run entry removed");
            set_run_entry(false)
        }
        Err(why) => {
            exit_log(&format!("autostart: sign-in task not registered ({why}); Run entry kept"));
            set_run_entry(true)
        }
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Decode a NUL-terminated (or full) UTF-16 buffer.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[cfg(test)]
mod autostart_tests {
    use super::sign_in_task_xml;

    #[test]
    fn the_sign_in_task_is_for_this_user_only_and_never_elevated() {
        let xml = sign_in_task_xml(r"C:\Users\R&D\AppData\Local\Herzbar\herzbar.exe", r"DESK\r<i>ch");
        // The trigger and the principal name the same user: no other account's sign-in starts it.
        assert_eq!(xml.matches(r"<UserId>DESK\r&lt;i&gt;ch</UserId>").count(), 2);
        assert!(xml.contains("<LogonTrigger>"));
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(xml.contains(r"<Command>C:\Users\R&amp;D\AppData\Local\Herzbar\herzbar.exe</Command>"));
        // A bar that runs all day: no time limit, and it starts on battery.
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
    }
}
