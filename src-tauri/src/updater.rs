//! Silent self-update from GitHub Releases (`latest.json`, signed with the Tauri updater key).
//!
//! Only on demand, from the button in Settings (`check_for_update`): never on its own. A newer release is
//! downloaded, the native taskbar is restored (invariant 2), then the passive NSIS installer replaces the exe and
//! relaunches lucent. A dev / cargo build (`debug_assertions`) never installs.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::AppState;
use crate::win32::taskbar::{self, TaskbarMode};
use crate::win32::window_manager;

/// One check (and install) at a time: the loop and the Settings button share it.
static BUSY: AtomicBool = AtomicBool::new(false);
const FORK: bool = true;

/// `None`: this is the latest version. `Some(version)`: that release is downloading and installs on its own.
pub async fn check(app: &AppHandle) -> Result<Option<String>, String> {
    // Herzknoten fork: upstream's releases would replace this build with the public Lucent, so the
    // fork never checks them. It updates by rebuilding from its own branch.
    if FORK {
        let _ = app;
        return Err("this is the Herzknoten fork of Lucent: it updates from its own branch, not upstream releases".into());
    }
    if BUSY.swap(true, Ordering::SeqCst) {
        return Err("an update check is already running".into());
    }
    let found = match app.updater() {
        Ok(updater) => updater.check().await.map_err(|e| e.to_string()),
        Err(err) => Err(err.to_string()),
    };
    let update = match found {
        Ok(Some(update)) if !cfg!(debug_assertions) => update,
        other => {
            BUSY.store(false, Ordering::SeqCst);
            return other.map(|u| u.map(|u| u.version));
        }
    };
    let version = update.version.clone();
    crate::win32::exit_log(&format!("update: installing {version}"));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(err) = install(&app, update).await {
            crate::win32::exit_log(&format!("update install failed: {err}"));
        }
        BUSY.store(false, Ordering::SeqCst);
    });
    Ok(Some(version))
}

async fn install(app: &AppHandle, update: Update) -> tauri_plugin_updater::Result<()> {
    let result = update.download_and_install(|_, _| {}, || crate::win32::taskbar::restore_for_exit()).await;
    if result.is_err() && taskbar::quitting() {
        // The installer never took over (an antivirus blocked it, the download was refused...) and Lucent keeps
        // running: hand the taskbar back to the user's mode instead of leaving Windows' bar out next to the dock,
        // unable to hide it again until the next start (#13).
        taskbar::cancel_quit();
        let mode = app.state::<AppState>().settings.read().taskbar_mode.clone();
        taskbar::apply(TaskbarMode::parse(&mode));
        window_manager::layout_windows(app);
    }
    result
}
