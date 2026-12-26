//! Tauri command surface. Every command returns `Result<_, String>` so the frontend gets a
//! readable error instead of a rejected promise with an opaque payload.

use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use crate::AppState;
use crate::graphics;
use crate::providers::api_poller::{self, ProviderResult};
use crate::providers::prayer_times::{self, Mosque};
use crate::storage::db::{ScreenTimeDay, Todo};
use crate::storage::secrets;
use crate::storage::settings::Settings;
use crate::providers::accounts::{self, AccountStatus};
use crate::win32::app_search::{self, AppHit, PathHit};
use crate::win32::brightness::{self, Display};
use crate::win32::clipboard;
use crate::win32::apps_enum::{self, AppEntry};
use crate::win32::audio::{self, AppAudio, AudioState};
use crate::win32::liner;
use crate::win32::tray_icons::{self, TrayIcon};
use crate::win32::media_smtc::{self, MediaCommand, MediaState};
use crate::win32::taskbar::{self, TaskbarMode};
use crate::win32::telemetry;
use crate::win32::window_manager::{self, DockLayout, HitRect};

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings.read().clone()
}

/// Replace the settings document and apply every side effect of what changed.
#[tauri::command]
pub fn update_settings(app: AppHandle, state: State<'_, AppState>, mut settings: Settings) -> Result<Settings, String> {
    settings.cap_custom_css();
    settings.cap_tray_pinned();
    let previous = state.settings.read().clone();
    settings.save(&state.db)?;
    *state.settings.write() = settings.clone();
    crate::diagnostics::settings_saved(&previous, &settings);

    if previous.taskbar_mode != settings.taskbar_mode {
        taskbar::apply(TaskbarMode::parse(&settings.taskbar_mode));
    }
    if previous.position != settings.position
        || previous.size != settings.size
        || previous.monitor != settings.monitor
        || previous.dock_all_monitors != settings.dock_all_monitors
        || previous.dock_offset != settings.dock_offset
        || previous.full_width != settings.full_width
        || previous.bar_islands != settings.bar_islands
        || previous.bar_timeline != settings.bar_timeline
        || previous.reserves_space() != settings.reserves_space()
    {
        window_manager::relayout_and_broadcast(&app);
    }
    if previous.search_hotkey != settings.search_hotkey {
        crate::win32::sentinel::set_search_hotkey(settings.search_hotkey);
    }
    if previous.approve_hotkey != settings.approve_hotkey {
        crate::win32::sentinel::set_approve_hotkey(&settings.approve_hotkey);
    }
    if previous.mic_hotkey != settings.mic_hotkey {
        crate::win32::sentinel::set_mic_hotkey(&settings.mic_hotkey);
    }
    if previous.launch_at_login != settings.launch_at_login {
        crate::win32::set_launch_at_login(settings.launch_at_login)?;
    }
    if previous.theme != settings.theme {
        crate::app_icon::apply(&app);
    }
    if previous.language != settings.language {
        crate::refresh_tray_language(&app, &settings.language);
    }
    crate::win32::genie::set_style(&settings.window_animation_style, &settings.window_animation_speed);
    crate::win32::genie::set_title_bar_hook(settings.macos_window_animation);
    if !settings.win_key_search && !settings.win_key_menu {
        crate::win32::win_key::set_lone_wanted(&app, false); // never wait on the dock to give Start back
    } else if previous.win_key_digits != settings.win_key_digits {
        crate::win32::win_key::apply(&app);
    }
    crate::win32::os::set_eco_setting(settings.eco_mode);
    if previous.theme != settings.theme || previous.clear_mode != settings.clear_mode || previous.capture_visible != settings.capture_visible
        || previous.glass_all_monitors != settings.glass_all_monitors
    {
        graphics::configure(&app, settings.uses_glass_capture(), settings.capture_visible, settings.glass_all_monitors);
    }
    let providers_changed = serde_json::to_value(&previous.providers).ok() != serde_json::to_value(&settings.providers).ok();
    if previous.simulation != settings.simulation || providers_changed {
        let handle = app.clone();
        tauri::async_runtime::spawn(async move { api_poller::refresh_all(&handle).await });
    } else if previous.prayer.source != settings.prayer.source || prayer_times::config_key(&previous.prayer) != prayer_times::config_key(&settings.prayer) {
        let handle = app.clone();
        tauri::async_runtime::spawn(async move { api_poller::refresh(&handle, "prayer").await });
    }
    app.emit("settings:changed", &settings).map_err(|e| e.to_string())?;
    Ok(settings)
}

// ---------------------------------------------------------------------------------------------
// Dock geometry & windows
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub fn get_dock_layout(app: AppHandle) -> Result<DockLayout, String> {
    window_manager::layout_windows(&app).ok_or_else(|| "no monitor available".to_string())
}

/// `rects` are physical pixels relative to the calling window. `capture_all` makes the whole
/// window interactive (used during drags and while a menu is open).
#[tauri::command]
pub fn set_hit_regions(window: WebviewWindow, rects: Vec<HitRect>, capture_all: bool, hold: bool, css_width: f64) {
    window_manager::set_hit_regions(window, rects, capture_all, hold, css_width);
}

/// The acrylic is held back for now (DWM settling): the bar draws its own dark surface.
#[tauri::command]
pub fn bar_backdrop_held() -> bool {
    crate::win32::backdrop::held()
}

/// « Windows 11 dark »: the taskbar's acrylic under the bar (`rect` in CSS px of a page `css_width` wide), or none.
#[tauri::command]
pub fn set_bar_backdrop(app: AppHandle, window: WebviewWindow, rects: Vec<[f64; 4]>, css_width: f64, radius: f64) -> bool {
    // False: put off until Windows has settled (the page draws a plain dark bar and asks again).
    let now = !crate::win32::dwm_guard::quiet();
    let on = app.state::<AppState>().settings.read().acrylic_backdrop;
    // Right after a resume / unlock DWM is fragile (udwm.dll crashes): acrylic waits for it to settle.
    let key = format!("backdrop:{}", window.label());
    if !now {
        // Not drawn yet, but what no longer fits is hidden at once: islands move whenever an app opens.
        crate::win32::backdrop::note(&app, &window, if on { rects.clone() } else { Vec::new() }, css_width, radius);
    }
    crate::win32::dwm_guard::when_settled(&key, move || crate::win32::backdrop::set(&app, &window, if on { rects.clone() } else { Vec::new() }, css_width, radius));
    now
}

/// "off" | "on" | "taken": whether Alt+Space is Herzbar's (`searchHotkey`), or another program holds it.
/// The microphone mute shortcut registered now, None when the wanted one is taken (build 162).
#[tauri::command]
pub fn mic_hotkey_status() -> Option<String> {
    crate::win32::sentinel::mic_hotkey()
}

#[tauri::command]
pub fn approve_hotkey_status() -> Option<String> {
    crate::win32::sentinel::approve_hotkey()
}

#[tauri::command]
pub fn search_hotkey_status() -> &'static str {
    crate::win32::sentinel::search_hotkey_status()
}

#[tauri::command]
pub fn overlay_ready(app: AppHandle, window: WebviewWindow) {
    let label = window.label().to_string();
    // Win32 show + SetWindowPos belong on the main thread.
    let h = app.clone();
    let _ = app.run_on_main_thread(move || {
        // The main dock's page is up: only now does the taskbar go (see `setup`).
        if label == "dock" && window_manager::first_dock_report() {
            let mode = h.state::<AppState>().settings.read().taskbar_mode.clone();
            taskbar::apply(TaskbarMode::parse(&mode));
        }
        window_manager::mark_overlay_ready(&h, &label);
    });
}

#[tauri::command]
pub fn snap_dock_to_cursor(app: AppHandle) -> Result<String, String> {
    window_manager::snap_to_cursor(&app)
        .map(|edge| edge.as_str().to_string())
        .ok_or_else(|| "cursor is not over a monitor".to_string())
}

#[tauri::command]
pub fn set_dock_position(app: AppHandle, state: State<'_, AppState>, position: String) -> Result<(), String> {
    if !["top", "bottom", "left", "right"].contains(&position.as_str()) {
        return Err(format!("invalid dock position '{position}'"));
    }
    let settings = {
        let mut settings = state.settings.write();
        settings.position = position;
        settings.save(&state.db)?;
        settings.clone()
    };
    window_manager::relayout_and_broadcast(&app);
    app.emit("settings:changed", &settings).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_taskbar_mode(app: AppHandle, state: State<'_, AppState>, mode: String) -> Result<(), String> {
    let parsed = TaskbarMode::parse(&mode);
    let settings = {
        let mut settings = state.settings.write();
        settings.taskbar_mode = mode;
        settings.save(&state.db)?;
        settings.clone()
    };
    taskbar::apply(parsed);
    app.emit("settings:changed", &settings).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn restore_taskbar_and_quit(app: AppHandle) {
    crate::restore_and_quit(&app, "Restaurer la barre des tâches et quitter (dock menu / tray card)");
}

/// Show the picker / settings window, creating it on demand. Async on purpose: creating a window
/// from a synchronous command deadlocks on Windows.
#[tauri::command]
pub async fn open_window(app: AppHandle, label: String, tab: Option<String>) -> Result<(), String> {
    window_manager::open_modal(&app, &label, tab.as_deref())
}

/// Destroy the picker / settings window so its WebView2 renderer does not linger in memory.
#[tauri::command]
pub async fn close_window(app: AppHandle, label: String) -> Result<(), String> {
    window_manager::close_modal(&app, &label)
}

/// Show a Herzbar toast; the toast window is created on demand (see `window_manager::push_toast`).
/// Async on purpose: a sync command runs on the main thread, and building the window there (inside
/// the IPC handler) deadlocks WebView2.
#[tauri::command]
pub async fn push_toast(app: AppHandle, spec: serde_json::Value) {
    window_manager::push_toast(&app, spec);
}

/// The toast page is listening: toasts pushed while it started.
#[tauri::command]
pub fn toast_take_pending() -> Vec<serde_json::Value> {
    window_manager::toast_take_pending()
}

/// The calling window shows live telemetry, or stopped showing it (`telemetry::set_demand`).
#[tauri::command]
pub fn set_telemetry_demand(window: WebviewWindow, wanted: bool) {
    telemetry::set_demand(window.label(), wanted);
}

/// The calling window shows a GPU reading (GPU tile, system monitor), or stopped showing one.
#[tauri::command]
pub fn set_gpu_demand(window: WebviewWindow, wanted: bool) {
    telemetry::set_gpu_demand(window.label(), wanted);
}

/// The last toast faded: the toast window and its renderer go away.
#[tauri::command]
pub async fn toast_idle(app: AppHandle) {
    window_manager::toast_idle(&app);
}

// ---------------------------------------------------------------------------------------------
// Liquid glass
// ---------------------------------------------------------------------------------------------

/// `rect` = pill bounds in physical px relative to the dock window.
#[tauri::command]
pub fn set_glass_rect(window: WebviewWindow, rect: HitRect) -> Result<(), String> {
    let raw = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
    let mut win = RECT::default();
    unsafe { GetWindowRect(HWND(raw as *mut core::ffi::c_void), &mut win) }.map_err(|e| e.to_string())?;
    let left = win.left + rect[0].round() as i32;
    let top = win.top + rect[1].round() as i32;
    let pill = RECT { left, top, right: left + rect[2].round() as i32, bottom: top + rect[3].round() as i32 };
    // The main dock owns the main capture. Extra docks (`dock-1`…) once sent their rect there too, and the capture
    // jumped between screens every 2 s (the glass looped between its backdrop and the other screen's apps): they
    // get their own capture, only with « Verre liquide sur tous les écrans ».
    match window.label() {
        "dock" => graphics::set_rect(pill),
        label => graphics::set_extra_rect(&window.app_handle().clone(), label, raw, pill),
    }
    Ok(())
}

#[tauri::command]
pub fn get_glass_status() -> String {
    graphics::status()
}

/// The Start menu's card rect (CSS px, `[x, y, w, h]`) while it is open, `None` once closed: the desktop
/// behind it is captured so the menu is real glass.
#[tauri::command]
pub fn set_menu_backdrop(app: AppHandle, rect: Option<[f64; 4]>, css_width: f64) {
    crate::win32::window_manager::set_menu_backdrop(&app, rect, css_width);
}

/// The signed-in user's display name, as the Start menu shows it ("Ayoub A"), else the account name.
#[tauri::command]
pub fn user_display_name() -> String {
    use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    let ok = unsafe { GetUserNameExW(NameDisplay, Some(windows::core::PWSTR(buf.as_mut_ptr())), &mut len) };
    if ok && len > 0 {
        return String::from_utf16_lossy(&buf[..len as usize]);
    }
    std::env::var("USERNAME").unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Apps
// ---------------------------------------------------------------------------------------------

/// « Applications de cet écran uniquement » (`appsScope` = "monitor"): windows on another monitor than the
/// dock are left out; pins always stay.
#[tauri::command]
pub async fn list_apps(app: AppHandle, window: WebviewWindow) -> Result<Vec<AppEntry>, String> {
    let only_monitor = app.state::<AppState>().settings.read().apps_scope == "monitor";
    // Each dock lists the windows of its own screen; other callers use the main dock's.
    let dock_window = if window_manager::is_dock_label(window.label()) { Some(window) } else { app.get_webview_window("dock") };
    let dock = if only_monitor { dock_window.and_then(|w| w.hwnd().ok()).map(|h| h.0 as isize) } else { None };
    blocking(move || {
        let mut apps = apps_enum::list_apps();
        if let Some(dock) = dock {
            use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
            let on = |h: isize| unsafe { MonitorFromWindow(HWND(h as *mut core::ffi::c_void), MONITOR_DEFAULTTONEAREST) };
            let target = on(dock);
            for a in apps.iter_mut() {
                a.windows.retain(|w| on(w.hwnd as isize) == target);
                a.is_active = a.windows.iter().any(|w| w.is_active);
            }
            apps.retain(|a| a.pinned_path.is_some() || !a.windows.is_empty());
        }
        Ok(apps)
    })
    .await
}

fn save_pins(state: &AppState, pins: Vec<apps_enum::Pin>) -> Result<(), String> {
    let json = serde_json::to_string(&pins).map_err(|e| e.to_string())?;
    state.db.kv_set("pinned_apps", &json).map_err(|e| e.to_string())?;
    apps_enum::set_pins(pins);
    Ok(())
}

/// Appends to the Herzbar pin list (dock order = list order); no-op if already pinned.
#[tauri::command]
pub async fn pin_app(state: State<'_, AppState>, target: String, name: String, icon_key: String) -> Result<(), String> {
    let lookup = target.clone();
    let exe = blocking(move || Ok(apps_enum::target_exe(&lookup))).await?;
    let mut pins = apps_enum::pins();
    // Compared by stable key: an older version of the same Store app is the same app.
    let key = app_search::stable_key;
    let same = |p: &apps_enum::Pin| {
        key(&p.target) == key(&target) || matches!((&p.exe, &exe), (Some(a), Some(b)) if key(a) == key(b))
    };
    if !pins.iter().any(same) {
        pins.push(apps_enum::Pin { target, name, icon_key, exe });
    }
    save_pins(&state, pins)
}

/// « Ajouter une application… » and an .exe / .lnk dropped on the app bar: pins any program the user picks.
/// Only an existing local .exe or .lnk is accepted (the path comes from the page).
#[tauri::command]
pub async fn pin_paths(state: State<'_, AppState>, paths: Vec<String>) -> Result<usize, String> {
    let mut added = 0;
    for path in paths.into_iter().take(16) {
        let p = std::path::Path::new(&path);
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        if !(ext == "exe" || ext == "lnk") || !app_search::is_local_path(&path) || !p.is_file() {
            continue;
        }
        let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("App").to_string();
        pin_app(state.clone(), path.clone(), name, path).await?;
        added += 1;
    }
    if added == 0 { Err("not a program (.exe or .lnk)".into()) } else { Ok(added) }
}

/// Windows' open dialog for .exe / .lnk files; `None` when cancelled.
#[tauri::command]
pub async fn pick_program() -> Result<Option<String>, String> {
    blocking(crate::win32::file_drag::pick_program).await
}

/// Starts a Windows file drag of one Shelf item (only a path that is on the shelf).
#[tauri::command]
pub fn shelf_drag(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let on_shelf = shelf_view(&state).into_iter().any(|i| i.path.eq_ignore_ascii_case(&path));
    if !on_shelf {
        return Err("not on the shelf".into());
    }
    crate::win32::file_drag::start(vec![path])
}

#[tauri::command]
pub fn unpin_app(state: State<'_, AppState>, target: String) -> Result<(), String> {
    let mut pins = apps_enum::pins();
    pins.retain(|p| p.target != target);
    save_pins(&state, pins)
}

#[tauri::command]
pub async fn get_app_icon(key: String, px: Option<u32>) -> Result<Option<String>, String> {
    blocking(move || Ok(apps_enum::icon_data_url_at(&key, px.unwrap_or(64)))).await
}

/// The dock's app icons on screen, one entry per listed window (title-bar minimize genie target).
#[tauri::command]
pub fn set_dock_icon_rects(icons: Vec<(i64, [i32; 4])>) {
    use windows::Win32::Foundation::RECT;
    crate::win32::genie::set_icon_rects(
        icons.into_iter().map(|(hwnd, [left, top, right, bottom])| (hwnd as isize, RECT { left, top, right, bottom })).filter(|(_, r)| r.right > r.left && r.bottom > r.top),
    );
}

/// `icon`: the dock icon's screen rect [left, top, right, bottom] (physical px) for the genie animation.
#[tauri::command]
pub fn activate_window(hwnd: i64, icon: Option<[i32; 4]>) -> Result<(), String> {
    apps_enum::activate_window(hwnd, icon)
}

/// Pointer pressed on a dock icon: start the genie snapshot now, in case the release minimizes.
#[tauri::command]
pub fn genie_prepare(hwnd: i64) {
    apps_enum::genie_prepare(hwnd);
}

/// Settings › « Aperçu du génie »: a stand-in window pours from the Settings window into a dock icon
/// and back at the current speed (nothing real is minimized).
#[tauri::command]
pub fn preview_window_animation(window: tauri::WebviewWindow, app: AppHandle) -> Result<(), String> {
    use crate::win32::genie::Rf;
    let rect = |w: &tauri::WebviewWindow| -> Option<Rf> {
        let (p, s) = (w.outer_position().ok()?, w.outer_size().ok()?);
        Some(Rf { l: p.x as f32, t: p.y as f32, r: (p.x + s.width as i32) as f32, b: (p.y + s.height as i32) as f32 })
    };
    let from = rect(&window).ok_or("no window")?;
    let scale = window.scale_factor().unwrap_or(1.0) as f32;
    // A stand-in a little smaller than the Settings window, centred on it.
    let (cx, cy) = ((from.l + from.r) / 2.0, (from.t + from.b) / 2.0);
    let (hw, hh) = (0.34 * (from.r - from.l), 0.34 * (from.b - from.t));
    let area = Rf { l: (cx - hw).round(), t: (cy - hh).round(), r: (cx + hw).round(), b: (cy + hh).round() };
    // A real dock icon when the dock reported some, else the middle of the dock.
    let icon = crate::win32::genie::any_icon().map(Rf::from_rect).or_else(|| {
        let dock = rect(&app.get_webview_window("dock")?)?;
        let (x, y, half) = ((dock.l + dock.r) / 2.0, (dock.t + dock.b) / 2.0, 22.0 * scale);
        Some(Rf { l: x - half, t: y - half, r: x + half, b: y + half })
    });
    crate::win32::genie_funnel::preview(area, icon.ok_or("no dock")?);
    Ok(())
}

#[tauri::command]
pub async fn launch_app(path: String) -> Result<(), String> {
    blocking(move || {
        let out = launch_checked(&path);
        // Build 147: a pin that does nothing left no trace (the Outlook pin, 2026-12-14).
        if let Err(err) = &out {
            crate::win32::exit_log(&format!("launch failed: {path}: {err}"));
        }
        out
    })
    .await
}

/// Files dragged from Explorer onto a dock app icon: open them with that app.
#[tauri::command]
pub async fn open_files_with(path: String, files: Vec<String>) -> Result<(), String> {
    blocking(move || {
        check_target(&path)?;
        if path.to_ascii_lowercase().ends_with(".url") {
            return Err("internet shortcuts cannot open files".into());
        }
        if files.is_empty() || files.len() > 64 {
            return Err("drop between 1 and 64 files".into());
        }
        if let Some(bad) = files.iter().find(|f| !app_search::is_local_path(f) || f.contains('"') || !std::path::Path::new(f).exists()) {
            return Err(format!("{bad} is not an existing local path"));
        }
        apps_enum::open_files_with(&path, files)
    })
    .await
}

/// « Nouvelle fenêtre » in a running app's menu: a new browser window (profile shortcuts keep their profile), or the
/// app started again; never the already open window brought forward.
#[tauri::command]
pub async fn launch_new_window(path: String) -> Result<(), String> {
    blocking(move || {
        let path = app_search::packaged_target(&path).unwrap_or(path);
        check_target(&path)?;
        if path.to_ascii_lowercase().ends_with(".url") {
            return apps_enum::launch(&path);
        }
        apps_enum::launch_new_window(&path)
    })
    .await
}

fn launch_checked(path: &str) -> Result<(), String> {
    // An exe inside a Store package opens by its app id: the path changes with every update of the app.
    let by_id = app_search::packaged_target(path);
    let path = by_id.as_deref().unwrap_or(path);
    check_target(path)?;
    apps_enum::launch(path)
}

fn check_target(path: &str) -> Result<(), String> {
    // Packaged (MSIX / Store) apps: only AUMIDs the launcher index found in the AppsFolder, or a web app Start lists
    // (the index keeps its Start shortcut, which has the same name).
    if let Some(aumid) = path.strip_prefix(app_search::APPS_FOLDER_PREFIX) {
        if aumid.is_empty() || !(app_search::is_indexed(path) || apps_enum::web_app_in_start(aumid)) {
            return Err("this app is not in the app index".into());
        }
        return Ok(());
    }
    let lower = path.to_ascii_lowercase();
    if !(lower.ends_with(".lnk") || lower.ends_with(".exe") || lower.ends_with(".url")) || !std::path::Path::new(path).exists() {
        return Err("only existing .lnk / .url / .exe targets can be launched".into());
    }
    // Internet shortcuts can point anywhere: only the ones the launcher index found on disk.
    if lower.ends_with(".url") && !app_search::is_indexed(path) {
        return Err("this internet shortcut is not in the app index".into());
    }
    Ok(())
}

/// Quick folders, https links and a small allow-list of Windows URI schemes.
/// A URL scheme some installed app handles (HKEY_CLASSES_ROOT\<scheme> with « URL Protocol »).
fn protocol_registered(scheme: &str) -> bool {
    use windows::Win32::System::Registry::{HKEY, HKEY_CLASSES_ROOT, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW};
    use windows::core::PCWSTR;
    let name = crate::win32::wide(scheme);
    let value = crate::win32::wide("URL Protocol");
    let mut key = HKEY::default();
    unsafe {
        if RegOpenKeyExW(HKEY_CLASSES_ROOT, PCWSTR(name.as_ptr()), None, KEY_READ, &mut key).is_err() {
            return false;
        }
        let ok = RegQueryValueExW(key, PCWSTR(value.as_ptr()), None, None, None, None).is_ok();
        let _ = RegCloseKey(key);
        ok
    }
}

/// Pure: a Zoom web link (`https://<host>.zoom.us/j/<id>?pwd=…`) as the Zoom app's own link, which joins without the
/// browser page in between. None for anything else.
pub fn zoom_app_link(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    if !(host == "zoom.us" || host.ends_with(".zoom.us")) || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return None;
    }
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let id = path.strip_prefix("j/").or_else(|| path.strip_prefix("w/"))?.trim_end_matches('/');
    if id.is_empty() || id.len() > 12 || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let pwd = query
        .split(['&', '#'])
        .find_map(|p| p.strip_prefix("pwd="))
        .filter(|p| !p.is_empty() && p.len() <= 128 && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_'));
    Some(match pwd {
        Some(p) => format!("zoommtg://{host}/join?action=join&confno={id}&pwd={p}"),
        None => format!("zoommtg://{host}/join?action=join&confno={id}"),
    })
}

/// Build 131, « Join from Now »: a Zoom link opens in the Zoom app directly (when it is installed), any other meeting
/// link in the browser. Meeting mode follows by itself once the app takes the microphone.
#[tauri::command]
pub fn join_meeting(url: String) -> Result<(), String> {
    if !url.starts_with("https://") || url.len() > 2048 || url.chars().any(|c| c.is_control() || c == '"') {
        return Err("not a meeting link".into());
    }
    if let Some(app_link) = zoom_app_link(&url).filter(|_| protocol_registered("zoommtg")) {
        crate::win32::exit_log("join: Zoom app link");
        return apps_enum::shell_open(&app_link, None);
    }
    apps_enum::shell_open(&url, None)
}

#[tauri::command]
pub fn open_target(target: String) -> Result<(), String> {
    let shell = |arg: &str| apps_enum::shell_open("explorer.exe", Some(arg));
    match target.as_str() {
        "downloads" => shell("shell:Downloads"),
        "screenshots" => shell("shell:Screenshots"),
        "recent" => shell("shell:Recent"),
        "recycle-bin" => shell("shell:RecycleBinFolder"),
        "documents" => shell("shell:Personal"),
        "desktop" => shell("shell:Desktop"),
        "calendar-app" => apps_enum::shell_open("outlookcal:", None),
        // The Tasks flyout's « Todoist » (Richard, 2026-12-09: open the app, not the website). Only when the desktop
        // app registered its todoist:// scheme: an unknown scheme makes Windows offer the Store instead.
        "todoist-app" => {
            if protocol_registered("todoist") {
                apps_enum::shell_open("todoist://today", None)
            } else {
                apps_enum::shell_open("https://app.todoist.com/app/today", None)
            }
        }
        t if t.starts_with("https://") || t.starts_with("http://") => apps_enum::shell_open(t, None),
        t if t.starts_with("ms-settings:") => apps_enum::shell_open(t, None),
        // Windows' own network controls (Wi-Fi list, password entry, its captive-portal prompt). With the
        // taskbar hidden, Windows 11 does not show the taskbar-anchored network flyout
        // (ms-availablenetworks:), so it opens Quick Settings on its Wi-Fi page instead.
        "native-wifi" => {
            if crate::win32::os::version().build >= 22000 {
                apps_enum::shell_open("ms-actioncenter:controlcenter/&showFooter=true&allowPageNavigation=true", None)
            } else {
                apps_enum::shell_open("ms-availablenetworks:", None)
            }
        }
        _ => Err(format!("target '{target}' is not allowed")),
    }
}

/// Win+Alt+C (and a session row): bring up the window showing that Claude session.
#[tauri::command]
pub async fn focus_claude_session(state: tauri::State<'_, AppState>, title: String, desktop: Option<String>, needs_input: bool) -> Result<String, String> {
    let ring = state.settings.read().highlight_after_jump;
    blocking(move || apps_enum::focus_claude_session(&title, desktop.as_deref(), needs_input, ring).map(String::from)).await
}

/// Integrated launcher: fuzzy/prefix search over Start Menu, Desktop and App Paths.
#[tauri::command]
pub async fn search_installed_apps(query: String) -> Result<Vec<AppHit>, String> {
    blocking(move || Ok(app_search::search(&query))).await
}

/// Launcher: a typed local path (« C:Projects », « %APPDATA% », « ~Documents ») and its completions.
#[tauri::command]
pub async fn complete_path(query: String) -> Result<Vec<PathHit>, String> {
    blocking(move || Ok(app_search::complete_path(&query))).await
}

/// Folder -> Explorer at it; file -> Explorer with it selected (never executed).
#[tauri::command]
pub async fn open_path(path: String) -> Result<(), String> {
    blocking(move || app_search::open_path(&path)).await
}

// ---------------------------------------------------------------------------------------------
// Display brightness (WMI panel + DDC/CI monitors)
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub async fn get_brightness() -> Result<Vec<Display>, String> {
    blocking(|| Ok(brightness::list())).await
}

#[tauri::command]
pub async fn set_brightness(id: String, percent: u32) -> Result<Display, String> {
    blocking(move || brightness::set(&id, percent.min(100))).await
}

// ---------------------------------------------------------------------------------------------
// System volume
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub fn audio_state() -> AudioState {
    // Asked when a panel opens: also re-read the device list, so a device plugged in meanwhile is there.
    audio::refresh();
    audio::latest()
}

/// Build 154 (Richard, 2026-12-15): the sound Windows' own volume flyout plays when its slider is let go, so the new
/// level can be heard. It is the « Default Beep » of his sound scheme, on the default output, at the current volume;
/// nothing plays when that scheme entry is set to none.
#[tauri::command]
pub fn audio_feedback() {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
    let alias = crate::win32::wide(".Default");
    unsafe {
        let _ = PlaySoundW(windows::core::PCWSTR(alias.as_ptr()), None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT);
    }
}

#[tauri::command]
pub async fn audio_set_volume(volume: u32) -> Result<AudioState, String> {
    blocking(move || audio::set_volume(volume)).await
}

/// Mouse wheel: relative step (±2 / ±4) applied atomically on the audio thread.
#[tauri::command]
pub async fn audio_step(delta: i32) -> Result<AudioState, String> {
    blocking(move || audio::step(delta)).await
}

/// `muted: null` toggles.
#[tauri::command]
pub async fn audio_set_mute(muted: Option<bool>) -> Result<AudioState, String> {
    blocking(move || audio::set_mute(muted)).await
}

#[tauri::command]
pub async fn audio_set_device(id: String) -> Result<AudioState, String> {
    blocking(move || audio::set_default_device(id)).await
}

/// Per-app mixer: sessions on the default output, grouped by executable.
#[tauri::command]
pub async fn get_audio_sessions() -> Result<Vec<AppAudio>, String> {
    blocking(audio::sessions).await
}

#[tauri::command]
pub async fn set_app_volume(pid: u32, volume: u8) -> Result<Vec<AppAudio>, String> {
    blocking(move || audio::set_app_volume(pid, u32::from(volume))).await
}

#[tauri::command]
pub async fn set_app_mute(pid: u32, muted: bool) -> Result<Vec<AppAudio>, String> {
    blocking(move || audio::set_app_mute(pid, muted)).await
}

// ---------------------------------------------------------------------------------------------
// Notification-area (tray) icons, behind the dock's hidden-icons chevron
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub async fn get_tray_icons(app: AppHandle) -> Result<Vec<TrayIcon>, String> {
    crate::win32::tray_live::start(&app);
    blocking(|| Ok(tray_icons::list())).await
}

/// `action`: "open" | "settings" | "quit" act on the app itself; "menu" posts the app's own right
/// click to its tray host window (Err "menu-unavailable" when it has none or did not answer). The
/// Windows tray and its overflow are never shown or clicked.
/// The app's own tray menu. Resolves once the menu is open; `tray:menu-closed` follows when it is
/// dismissed, so the dock keeps the ^ card open under it meanwhile.
#[tauri::command]
pub async fn tray_icon_menu(app: AppHandle, id: String) -> Result<(), String> {
    let shown = blocking(move || tray_icons::open_menu(&id)).await?;
    tauri::async_runtime::spawn_blocking(move || {
        tray_icons::wait_closed(&shown, std::time::Duration::from_secs(120));
        let _ = app.emit("tray:menu-closed", ());
    });
    Ok(())
}

#[tauri::command]
pub async fn tray_icon_action(id: String, action: String) -> Result<tray_icons::Outcome, String> {
    let action = tray_icons::Action::parse(&action).ok_or_else(|| format!("unknown action '{action}'"))?;
    blocking(move || tray_icons::act(&id, action)).await
}

/// The Network panel's details (default-route adapter, IPv4, gateway, link speed).
#[tauri::command]
pub async fn network_details() -> Result<crate::win32::telemetry::NetworkDetails, String> {
    blocking(|| Ok(crate::win32::telemetry::network_details())).await
}

/// The Battery panel's details (driver capacity, cycles, rate), read when the panel opens.
#[tauri::command]
pub async fn battery_details() -> Result<crate::win32::battery::BatteryDetails, String> {
    blocking(|| Ok(crate::win32::battery::details())).await
}

/// A Windows update waits for a restart.
#[tauri::command]
pub async fn update_pending() -> Result<bool, String> {
    blocking(|| Ok(crate::win32::power::update_pending())).await
}

/// Windows' power mode for mains and battery, and whether Dell Optimizer is installed (Battery panel).
#[tauri::command]
pub async fn power_mode() -> Result<crate::win32::power_mode::PowerMode, String> {
    blocking(|| Ok(crate::win32::power_mode::read())).await
}

/// Set the power mode ("efficiency" | "balanced" | "performance") for the source the PC is on now.
#[tauri::command]
pub async fn set_power_mode(mode: String) -> Result<crate::win32::power_mode::PowerMode, String> {
    blocking(move || crate::win32::power_mode::set(&mode)).await
}

/// Dell Optimizer's power settings: one elevated `do-cli /get` (UAC prompt) per call, never polled.
#[tauri::command]
pub async fn dell_settings() -> Result<crate::win32::dell::DellSettings, String> {
    blocking(crate::win32::dell::read).await
}

/// Change one Dell Optimizer setting (one UAC prompt), then read them back is left to the page.
#[tauri::command]
pub async fn set_dell_setting(name: String, value: String) -> Result<(), String> {
    blocking(move || crate::win32::dell::set(&name, &value)).await
}

/// Whether the « Herzbar Dell helper » task exists (Dell changes without a UAC prompt each time).
#[tauri::command]
pub async fn dell_helper() -> Result<bool, String> {
    blocking(|| Ok(crate::win32::dell::helper_enabled())).await
}

/// Register (one UAC prompt, copies the exe into Program Files) or remove (one prompt) the helper task.
#[tauri::command]
pub async fn set_dell_helper(on: bool) -> Result<bool, String> {
    blocking(move || {
        if on { crate::win32::dell::enable_helper()? } else { crate::win32::dell::disable_helper()? }
        Ok(crate::win32::dell::helper_enabled())
    })
    .await
}

#[tauri::command]
pub fn dell_installed() -> bool {
    crate::win32::dell::installed()
}

#[tauri::command]
pub fn keep_awake_state() -> crate::win32::keep_awake::KeepAwake {
    crate::win32::keep_awake::current()
}

/// `minutes`: 0 turns it off, absent keeps awake until turned off, otherwise a timer (max a day).
#[tauri::command]
pub fn keep_awake_set(app: AppHandle, minutes: Option<u32>, display: bool) -> Result<crate::win32::keep_awake::KeepAwake, String> {
    crate::win32::keep_awake::set(&app, minutes, display)
}

// ---------------------------------------------------------------------------------------------
// Media
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub fn media_state() -> MediaState {
    media_smtc::latest()
}

/// A window shows the music visualizer (`on`, repeated every few seconds while it does) or stopped (win32/audio_viz.rs).
#[tauri::command]
pub fn audio_viz_subscribe(app: AppHandle, window: tauri::WebviewWindow, on: bool) {
    crate::win32::audio_viz::subscribe(&app, window.label(), on);
}

#[tauri::command]
pub async fn media_command(action: String) -> Result<(), String> {
    let command = match action.as_str() {
        "toggle" => MediaCommand::TogglePlayPause,
        "pause" => MediaCommand::Pause,
        "play" => MediaCommand::Play,
        "next" => MediaCommand::Next,
        "previous" => MediaCommand::Previous,
        _ => return Err(format!("unknown media action '{action}'")),
    };
    blocking(move || media_smtc::send(command)).await
}

/// Used by the pre-meeting automation.
#[tauri::command]
pub async fn media_pause() -> Result<(), String> {
    blocking(|| media_smtc::send(MediaCommand::Pause)).await
}

/// Artwork click: focus the running Liner window, or launch Liner. Other sources have no
/// reliable window to target, so they are left alone.
#[tauri::command]
pub async fn media_open_source() -> Result<String, String> {
    blocking(|| {
        let state = media_smtc::latest();
        if state.available && !state.is_liner {
            return Err("only the Liner player can be focused from the dock".into());
        }
        liner::focus_or_launch().map(|outcome| match outcome {
            liner::OpenOutcome::Focused => "focused".to_string(),
            liner::OpenOutcome::Launched => "launched".to_string(),
        })
    })
    .await
}

// ---------------------------------------------------------------------------------------------
// Screen time & telemetry controls
// ---------------------------------------------------------------------------------------------

/// Build 150: today's focus score and what is behind it (`focus.rs`).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusView {
    score: Option<u32>,
    switches_per_hour: Option<u32>,
    longest_s: i64,
    deep_s: i64,
    active_s: i64,
    interrupter: Option<String>,
    interrupter_glances: i64,
}

#[tauri::command]
pub fn get_focus_day(app: AppHandle, day: Option<String>) -> FocusView {
    let day = day.unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string());
    let d = crate::win32::screen_time::focus_day(&app, &day);
    let top = d.top_interrupter();
    FocusView {
        score: d.score(),
        switches_per_hour: d.switches_per_hour(),
        longest_s: d.longest_s,
        deep_s: d.deep_s,
        active_s: d.active_s,
        interrupter: top.as_ref().map(|(a, _)| a.clone()),
        interrupter_glances: top.map_or(0, |(_, n)| n),
    }
}

#[tauri::command]
pub async fn get_screen_time(app: AppHandle, day: Option<String>) -> Result<ScreenTimeDay, String> {
    let day = day.unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string());
    blocking(move || app.state::<AppState>().db.screen_time_day(&day).map_err(|e| e.to_string())).await
}

#[tauri::command]
pub async fn set_radio(kind: String, on: bool) -> Result<(), String> {
    blocking(move || telemetry::set_radio(&kind, on)).await
}

#[tauri::command]
pub async fn set_hotspot(on: bool) -> Result<(), String> {
    blocking(move || telemetry::set_hotspot(on)).await
}

/// Windows-button power section ("lock" | "sleep" | "restart" | "shutdown"). The menu confirms
/// restart / shut down before calling this.
#[tauri::command]
pub async fn power_action(action: String) -> Result<(), String> {
    let action = crate::win32::power::PowerAction::parse(&action).ok_or_else(|| format!("unknown power action '{action}'"))?;
    blocking(move || crate::win32::power::run(action)).await
}

/// Win+X menu of the Windows button. Only the fixed ids below run: the webview never passes a
/// path or command line, so this cannot launch arbitrary programs.
#[tauri::command]
pub async fn open_winx_item(id: String) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};
    let (verb, target, args, show) = match id.as_str() {
        "apps" => ("open", "ms-settings:appsfeatures", None, SW_SHOWNORMAL),
        "power-options" => ("open", "powercfg.cpl", None, SW_SHOWNORMAL),
        "eventvwr" => ("open", "eventvwr.msc", None, SW_SHOWNORMAL),
        "system" => ("open", "ms-settings:about", None, SW_SHOWNORMAL),
        "devmgmt" => ("open", "devmgmt.msc", None, SW_SHOWNORMAL),
        "network" => ("open", "ncpa.cpl", None, SW_SHOWNORMAL),
        "diskmgmt" => ("open", "diskmgmt.msc", None, SW_SHOWNORMAL),
        "compmgmt" => ("open", "compmgmt.msc", None, SW_SHOWNORMAL),
        "terminal" => ("open", "wt.exe", None, SW_SHOWNORMAL),
        "terminal-admin" => ("runas", "wt.exe", None, SW_SHOWNORMAL),
        "taskmgr" => ("open", "taskmgr.exe", None, SW_SHOWNORMAL),
        "settings" => ("open", "ms-settings:", None, SW_SHOWNORMAL),
        "explorer" => ("open", "explorer.exe", None, SW_SHOWNORMAL),
        "search" => return win_combo(0x53), // Win+S: ms-search: is not a registered protocol
        "run" => ("open", "rundll32.exe", Some("shell32.dll,#61"), SW_SHOWNORMAL),
        "signout" => ("open", "shutdown.exe", Some("/l"), SW_HIDE),
        // "Show desktop" shell object: toggles like Win+D.
        "desktop" => ("open", "explorer.exe", Some("shell:::{3080F90D-D7AD-11D9-BD98-0000947B0257}"), SW_SHOWNORMAL),
        _ => return Err(format!("unknown Win+X item '{id}'")),
    };
    blocking(move || apps_enum::shell_exec_sta(verb, target, args, show)).await
}

/// The bell on the bar and in the clock's panel: Windows' notification panel, open or closed (Win+N).
#[tauri::command]
pub async fn toggle_notifications() -> Result<(), String> {
    blocking(|| crate::win32::notification_center::toggle(|| win_combo(0x4E))).await
}

/// Win + `vk` through SendInput (the shell handles it whichever window has focus).
pub(crate) fn win_combo(vk: u16) -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_LWIN};
    let key = |k: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: k, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    let none = KEYBD_EVENT_FLAGS(0);
    let inputs = [key(VK_LWIN, none), key(VIRTUAL_KEY(vk), none), key(VIRTUAL_KEY(vk), KEYEVENTF_KEYUP), key(VK_LWIN, KEYEVENTF_KEYUP)];
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() { Ok(()) } else { Err("the key combination could not be sent".into()) }
}

/// Hover previews: every open window of a dock app entry with a scaled PrintWindow thumbnail.
#[tauri::command]
pub async fn get_app_window_previews(app_id: String) -> Result<Vec<crate::win32::window_previews::WindowPreview>, String> {
    blocking(move || Ok(crate::win32::window_previews::previews(&app_id))).await
}

/// Preview click: that window to the front (restored when minimized). Not `close_window`, which
/// closes lucent's own modal windows.
#[tauri::command]
pub async fn focus_app_window(hwnd: i64) -> Result<(), String> {
    blocking(move || crate::win32::window_previews::focus(hwnd)).await
}

/// Preview × button / « Close window »: WM_SYSCOMMAND SC_CLOSE to that app window, like the Windows taskbar.
#[tauri::command]
pub async fn close_app_window(hwnd: i64) -> Result<(), String> {
    blocking(move || crate::win32::window_previews::close(hwnd)).await
}

/// The main dock turns the lone-Windows-key hook on while `winKeyMenu` is on (its Start button is shown) or
/// `winKeySearch` is on and its Search widget is shown, and off otherwise (Start then opens as usual). Extra docks are refused.
#[tauri::command]
pub fn set_win_key_search(app: AppHandle, window: WebviewWindow, enabled: bool) -> Result<(), String> {
    if window.label() != "dock" {
        return Err("only the main dock owns the Windows key".into());
    }
    crate::win32::win_key::set_lone_wanted(&app, enabled);
    Ok(())
}

/// The dock page handled lone Windows key press `press` (`winkey:press`): it is alive.
#[tauri::command]
pub fn winkey_ack(press: u64) {
    crate::win32::win_key::answered(press);
}

/// Settings' « Check for updates »: `None` when this is the latest version, else the version now downloading
/// (the installer then replaces and relaunches Herzbar; a dev build only reports it).
#[tauri::command]
pub async fn check_for_update(app: AppHandle) -> Result<Option<String>, String> {
    crate::updater::check(&app).await
}

#[tauri::command]
pub fn set_keyboard_watch(window: WebviewWindow, on: bool) {
    crate::win32::sentinel::set_keyboard_watch(window.label(), on);
}

#[tauri::command]
pub fn keyboard_label() -> String {
    crate::win32::sentinel::keyboard_label()
}

#[tauri::command]
pub fn keyboard_layouts() -> Vec<telemetry::KeyboardLayoutEntry> {
    telemetry::keyboard_layouts()
}

#[tauri::command]
pub fn set_keyboard_layout(hkl: i64) -> Result<(), String> {
    telemetry::set_keyboard_layout(hkl)
}

// ---------------------------------------------------------------------------------------------
// Providers & secrets
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub fn get_providers() -> Vec<ProviderResult> {
    api_poller::snapshot()
}

#[tauri::command]
pub async fn refresh_provider(app: AppHandle, id: String) -> Result<ProviderResult, String> {
    if !api_poller::PROVIDERS.contains(&id.as_str()) {
        return Err(format!("unknown provider '{id}'"));
    }
    Ok(api_poller::refresh(&app, &id).await)
}

#[tauri::command]
pub fn set_secret(app: AppHandle, state: State<'_, AppState>, name: String, value: String) -> Result<Vec<String>, String> {
    secrets::set(&state.db, &name, &value)?;
    let handle = app.clone();
    tauri::async_runtime::spawn(async move { api_poller::refresh_all(&handle).await });
    Ok(secrets::names(&state.db))
}

#[tauri::command]
pub fn account_status(app: AppHandle, provider: String) -> Result<AccountStatus, String> {
    if !accounts::LOGIN_PROVIDERS.contains(&provider.as_str()) {
        return Err(format!("no account for '{provider}'"));
    }
    Ok(accounts::status(&app, &provider))
}

/// « Se connecter avec … »: open the official CLI login and watch for its credentials.
#[tauri::command]
pub fn account_login(app: AppHandle, provider: String) -> Result<(), String> {
    accounts::start_login(&app, &provider)
}

/// Claude sessions widget: this PC's own Claude Code sessions plus the configured status endpoint's (rec-dev),
/// polled by the tile. Either source alone is enough; the endpoint's error is passed on only when it is the only one.
#[tauri::command]
pub async fn claude_sessions(app: AppHandle) -> Result<serde_json::Value, String> {
    let url = app.state::<AppState>().settings.read().providers.claude_sessions_url.clone();
    let local = tauri::async_runtime::spawn_blocking(crate::providers::claude_local::sessions).await.unwrap_or_default();
    // The long poll has the answer already, unless it has a problem.
    let kept = if url.trim().is_empty() { None } else { crate::providers::claude_local::fresh_remote(&url) };
    let kept_at = kept.as_ref().map(|(_, at)| *at);
    let remote = match kept {
        Some((v, _)) => Ok(v),
        None if url.trim().is_empty() => Err("unconfigured".to_string()),
        None => crate::providers::stack::claude_sessions(&url).await,
    };
    let configured = !matches!(&remote, Err(e) if e == "unconfigured");
    // Not answering: its last rows stay, as in the pushed list, marked with `remoteAt`.
    let last = if remote.is_err() && configured { crate::providers::claude_local::last_remote() } else { None };
    if let Err(e) = &remote
        && local.is_empty()
        && last.is_none()
    {
        return Err(e.clone());
    }
    let remote_error = remote.as_ref().err().filter(|e| e.as_str() != "unconfigured").cloned();
    let sessions = crate::providers::claude_local::merge(remote.as_ref().ok().or(last.as_ref()), local);
    let remote_at = if remote.is_ok() { kept_at.or_else(|| Some(chrono::Utc::now().timestamp_millis())) } else { crate::providers::claude_local::remote_at() };
    Ok(serde_json::json!({ "sessions": sessions, "generatedAt": chrono::Utc::now().to_rfc3339(), "remoteError": remote_error, "remoteAt": remote_at }))
}

/// Answers a Claude session's permission prompt from the bar (build 158).
#[tauri::command]
pub async fn claude_approval_decide(app: AppHandle, id: String, allow: bool) -> Result<(), String> {
    let url = app.state::<AppState>().settings.read().providers.claude_sessions_url.clone();
    let key = crate::providers::claude_local::approve_key().ok_or("this bar is not paired with claude-status")?;
    let out = crate::providers::stack::claude_decide(&url, &key, &id, allow).await;
    crate::win32::exit_log(&format!("claude approvals: {} -> {}", if allow { "allow" } else { "deny" }, if out.is_ok() { "sent" } else { "failed" }));
    out
}

/// Drop verbs: copy the dropped paths as text.
#[tauri::command]
pub async fn drop_copy_paths(paths: Vec<String>) -> Result<(), String> {
    blocking(move || crate::win32::clipboard::copy_text(&crate::win32::drop_verbs::paths_text(&paths))).await
}

/// Claude sessions: put a session's resume command on the clipboard.
#[tauri::command]
pub async fn copy_text(text: String) -> Result<(), String> {
    blocking(move || crate::win32::clipboard::copy_text(&text)).await
}

/// Drop verbs: copy the dropped files into the configured folder; returns how many.
#[tauri::command]
pub async fn drop_send_folder(app: AppHandle, paths: Vec<String>) -> Result<usize, String> {
    let folder = app.state::<AppState>().settings.read().providers.drop_folder.clone();
    blocking(move || crate::win32::drop_verbs::send_to_folder(&paths, &folder)).await
}

/// Drop verbs: Taildrop the dropped files to one of the configured devices (Settings: names, comma-separated);
/// returns how many. Only a configured name is accepted.
#[tauri::command]
pub async fn drop_taildrop(app: AppHandle, paths: Vec<String>, device: Option<String>) -> Result<usize, String> {
    let configured = crate::win32::drop_verbs::devices(&app.state::<AppState>().settings.read().providers.taildrop_device);
    let device = match device {
        Some(d) => configured.into_iter().find(|c| c.eq_ignore_ascii_case(d.trim())).ok_or("That device is not in Settings")?,
        None => configured.into_iter().next().unwrap_or_default(),
    };
    blocking(move || crate::win32::drop_verbs::taildrop(&paths, &device)).await
}

// Syncthing folders (win32/syncthing.rs): the local REST API, syncfit's folders refused in the backend.
use crate::win32::syncthing;

#[tauri::command]
pub async fn syncthing_overview(app: AppHandle) -> Result<syncthing::Overview, String> {
    syncthing::overview(&app).await
}

#[tauri::command]
pub async fn syncthing_set_paused(app: AppHandle, id: String, paused: bool) -> Result<(), String> {
    syncthing::set_paused(&app, &id, paused).await
}

#[tauri::command]
pub async fn syncthing_rescan(id: String) -> Result<(), String> {
    syncthing::rescan(&id).await
}

#[tauri::command]
pub async fn syncthing_set_auto_pause(app: AppHandle, id: String, on: bool) -> Result<(), String> {
    syncthing::set_auto_pause(&app, &id, on).await
}

#[tauri::command]
pub async fn syncthing_add_folder(app: AppHandle, label: String, path: String, kind: String, devices: Vec<String>) -> Result<String, String> {
    syncthing::add_folder(&app, &label, &path, &kind, &devices).await
}

#[tauri::command]
pub async fn syncthing_remove_folder(app: AppHandle, id: String) -> Result<(), String> {
    syncthing::remove_folder(&app, &id).await
}

#[tauri::command]
pub async fn syncthing_edit_folder(id: String, label: Option<String>, kind: Option<String>, devices: Option<Vec<String>>) -> Result<(), String> {
    syncthing::edit_folder(&id, label, kind, devices).await
}

#[tauri::command]
pub async fn syncthing_edits() -> Vec<syncthing::Edit> {
    syncthing::edits()
}

#[tauri::command]
pub async fn syncthing_start() -> Result<(), String> {
    blocking(syncthing::start_syncthing).await
}

#[tauri::command]
pub async fn pick_folder() -> Result<Option<String>, String> {
    blocking(crate::win32::file_drag::pick_folder).await
}

/// syncfit: the last read of its widget.json.
#[tauri::command]
pub async fn syncfit_status() -> Result<crate::win32::syncfit::Status, String> {
    blocking(|| Ok(crate::win32::syncfit::current())).await
}

/// syncfit: he could see this failed send or repair warning on the bar, or dismissed the send. True: the send was news
/// (its one popup is due).
#[tauri::command]
pub async fn syncfit_seen(shown: Option<String>, dismissed: Option<String>, repair: bool) -> Result<bool, String> {
    // Behind a fullscreen app he sees neither tile nor popup, whatever the page thinks (it may just have started).
    if dismissed.is_none() && window_manager::overlays_hidden() {
        return Err("The bar is hidden".into());
    }
    blocking(move || crate::win32::syncfit::mark_seen(shown, dismissed, repair)).await
}

/// Show a sync conflict's file in Explorer (nothing is opened or changed).
#[tauri::command]
pub async fn syncfit_conflict_show(folder: String, path: String) -> Result<(), String> {
    let rel = crate::win32::syncfit::inside(&path).ok_or("That path leads outside its folder")?;
    let folders = crate::win32::syncthing::paths_of(&folder).await?;
    blocking(move || {
        let file = folders.iter().map(|f| f.join(&rel)).find(|p| p.exists()).ok_or("That copy is no longer there")?;
        apps_enum::shell_open("explorer.exe", Some(&format!("/select,\"{}\"", file.display()))).map(|_| ())
    })
    .await
}

/// syncfit: send files (dropped, or `None` for the files on the clipboard) through its headless enqueue.
#[tauri::command]
pub async fn syncfit_send(paths: Option<Vec<String>>) -> Result<crate::win32::syncfit::Send, String> {
    blocking(move || {
        let paths = match paths {
            Some(p) => p,
            None => crate::win32::clipboard::copied_files()?,
        };
        if paths.is_empty() {
            return Err("No copied files on the clipboard (copy them in Explorer first)".into());
        }
        crate::win32::syncfit::send(&paths)
    })
    .await
}

// Presenting mode: while on, every bar blanks what others should not see on a shared screen (mail counts, revenue,
// tasks, meeting titles, AI usage). Never saved: a restart always comes back with it off.
static PRESENTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn broadcast_presenting(app: &AppHandle, on: bool) {
    PRESENTING.store(on, std::sync::atomic::Ordering::SeqCst);
    let _ = app.emit("presenting:changed", on);
}

pub fn toggle_presenting(app: &AppHandle) {
    let on = !PRESENTING.load(std::sync::atomic::Ordering::SeqCst);
    broadcast_presenting(app, on);
}

/// Meeting mode, build 119 (Richard, 2026-12-13: « only when sharing a screen that specific monitor's tiles should be
/// hidden »): a call alone no longer blanks anything. While Zoom shares a screen in meeting mode, only the bars on the
/// shared monitor go private (`presenting:auto`, per window). Settings: « Private while sharing ».
pub fn on_call_changed(app: &AppHandle, active: bool) {
    if !active {
        on_share(app, None);
    }
    call_devices(app, active);
}

/// What a call switched away from: (previous default id, the call device it switched to), per direction.
static CALL_DEVICES_BEFORE: parking_lot::Mutex<(Option<(String, String)>, Option<(String, String)>)> = parking_lot::Mutex::new((None, None));

/// Pure: the switch a call start makes for one direction. `(id, is_default)` endpoints; `wanted` from Settings.
/// None when nothing is chosen, the device is not connected, or it is the default already.
pub fn call_switch(endpoints: &[(String, bool)], wanted: &str) -> Option<(String, String)> {
    if wanted.is_empty() || !endpoints.iter().any(|(id, _)| id == wanted) {
        return None;
    }
    let current = endpoints.iter().find(|(_, d)| *d).map(|(id, _)| id.clone())?;
    (current != wanted).then(|| (current, wanted.to_string()))
}

/// Pure: what a call end restores. Only when the call's device is still the default (he did not pick another one
/// during the call) and the previous one is still connected.
pub fn call_restore(endpoints: &[(String, bool)], before: &(String, String)) -> Option<String> {
    let (previous, call_device) = before;
    let still = endpoints.iter().any(|(id, d)| *d && id == call_device);
    (still && endpoints.iter().any(|(id, _)| id == previous)).then(|| previous.clone())
}

/// Build 133 (Richard picked « call device profile », 2026-12-13): a call switches to the microphone and output
/// chosen in Settings, and its end puts the previous ones back.
fn call_devices(app: &AppHandle, active: bool) {
    use crate::win32::av_mixer;
    let (want_in, want_out) = {
        let state = app.state::<AppState>();
        let s = state.settings.read();
        (s.call_input.clone(), s.call_output.clone())
    };
    let had = { let g = CALL_DEVICES_BEFORE.lock(); g.0.is_some() || g.1.is_some() };
    if (active && want_in.is_empty() && want_out.is_empty()) || (!active && !had) {
        return;
    }
    let Ok(st) = av_mixer::state() else { return };
    let ids = |list: &[av_mixer::Endpoint]| list.iter().map(|e| (e.id.clone(), e.is_default)).collect::<Vec<_>>();
    let (inputs, outputs) = (ids(&st.inputs), ids(&st.outputs));
    let mut before = CALL_DEVICES_BEFORE.lock();
    if active {
        if let Some(sw) = call_switch(&inputs, &want_in) {
            if av_mixer::set_input_device(&sw.1).is_ok() {
                before.0 = Some(sw);
            }
        }
        if let Some(sw) = call_switch(&outputs, &want_out) {
            if crate::win32::audio::set_default_device(sw.1.clone()).is_ok() {
                before.1 = Some(sw);
            }
        }
        crate::win32::exit_log(&format!("call devices: switched input {} output {}", before.0.is_some(), before.1.is_some()));
    } else {
        if let Some(prev) = before.0.take().and_then(|b| call_restore(&inputs, &b)) {
            let _ = av_mixer::set_input_device(&prev);
        }
        if let Some(prev) = before.1.take().and_then(|b| call_restore(&outputs, &b)) {
            let _ = crate::win32::audio::set_default_device(prev);
        }
        crate::win32::exit_log("call devices: previous devices back");
    }
}

/// The bars that are private because their monitor is being shared.
static SHARE_DOCKS: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());

/// Fed by the calls watcher on every read: the monitor Zoom shares, if any.
pub fn on_share(app: &AppHandle, monitor: Option<windows::Win32::Foundation::RECT>) {
    use std::sync::atomic::Ordering::SeqCst;
    if monitor.is_none() {
        SHARE_DISMISSED.store(false, SeqCst);
    }
    let wanted = app.state::<AppState>().settings.read().private_in_calls && crate::meeting::state().on && !SHARE_DISMISSED.load(SeqCst);
    let mut labels = match monitor.filter(|_| wanted) {
        Some(m) => crate::win32::window_manager::docks_on_monitor(app, m),
        None => Vec::new(),
    };
    labels.sort();
    let mut g = SHARE_DOCKS.lock();
    if *g == labels {
        return;
    }
    crate::win32::exit_log(&match monitor {
        Some(m) if !labels.is_empty() => format!("screen share: private bars {labels:?} on monitor {},{},{},{}", m.left, m.top, m.right, m.bottom),
        _ => "screen share: bars back".to_string(),
    });
    for label in app.webview_windows().into_keys().filter(|l| crate::win32::window_manager::is_dock_label(l)) {
        let _ = app.emit_to(label.as_str(), "presenting:auto", labels.contains(&label));
    }
    *g = labels;
}

#[tauri::command]
pub fn presenting_auto(window: WebviewWindow) -> bool {
    SHARE_DOCKS.lock().contains(&window.label().to_string())
}

/// The « Presenting » badge clicked while a share made it private: back for the rest of this share.
static SHARE_DISMISSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[tauri::command]
pub fn presenting_off(app: AppHandle) {
    SHARE_DISMISSED.store(true, std::sync::atomic::Ordering::SeqCst);
    broadcast_presenting(&app, false);
    on_share(&app, None);
    SHARE_DISMISSED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Meeting mode now (`meeting:changed` afterwards).
#[tauri::command]
pub fn meeting_state() -> crate::meeting::MeetingState {
    crate::meeting::state()
}

/// The capsule's override: `Some(true)` on, `Some(false)` off for this meeting, `None` automatic.
#[tauri::command]
pub fn meeting_set(app: AppHandle, manual: Option<bool>) -> crate::meeting::MeetingState {
    crate::meeting::set_manual(&app, manual)
}

#[tauri::command]
pub fn get_presenting() -> bool {
    PRESENTING.load(std::sync::atomic::Ordering::SeqCst)
}

#[tauri::command]
pub fn set_presenting(app: AppHandle, on: bool) {
    broadcast_presenting(&app, on);
}

/// Now slot: add a Todoist task with quick-add syntax, then refresh the list.
#[tauri::command]
pub async fn todoist_quick_add(app: AppHandle, text: String) -> Result<ProviderResult, String> {
    if app.state::<AppState>().settings.read().simulation {
        return Ok(api_poller::refresh(&app, "todoist").await);
    }
    let token = secrets::get(&app.state::<AppState>().db, "todoist_token").ok_or("no Todoist token")?;
    crate::providers::stack::todoist_quick_add(&token, &text).await?;
    Ok(api_poller::refresh(&app, "todoist").await)
}

/// Tasks flyout: the filter chips, (key, label). Read-only.
#[tauri::command]
pub async fn todoist_views(app: AppHandle) -> Result<Vec<(String, String)>, String> {
    if app.state::<AppState>().settings.read().simulation {
        return Ok(crate::providers::stack::view_list(&[("Ahead".into(), String::new()), ("Cleanup".into(), String::new())]));
    }
    let token = secrets::get(&app.state::<AppState>().db, "todoist_token").ok_or("no Todoist token")?;
    crate::providers::stack::todoist_views(&token).await
}

/// Tasks flyout: one chip's tasks, fetched when it is picked (the tile itself stays on the Now filter).
#[tauri::command]
pub async fn todoist_view(app: AppHandle, key: String) -> Result<serde_json::Value, String> {
    let (simulation, filter) = {
        let state = app.state::<AppState>();
        let s = state.settings.read();
        (s.simulation, s.providers.todoist_filter.clone())
    };
    if simulation {
        return Err("Filters need a Todoist token (simulation is on)".into());
    }
    let token = secrets::get(&app.state::<AppState>().db, "todoist_token").ok_or("no Todoist token")?;
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    crate::providers::stack::fetch_todoist_view(&token, &key, &filter, &today).await
}

/// Tasks widget: complete a Todoist task, then refresh the list.
#[tauri::command]
pub async fn todoist_close(app: AppHandle, id: String) -> Result<ProviderResult, String> {
    // Simulation: sample tasks are never sent to Todoist (the tile hides the ticked one itself).
    if app.state::<AppState>().settings.read().simulation {
        return Ok(api_poller::refresh(&app, "todoist").await);
    }
    let token = secrets::get(&app.state::<AppState>().db, "todoist_token").ok_or("no Todoist token")?;
    crate::providers::stack::todoist_close(&token, &id).await?;
    Ok(api_poller::refresh(&app, "todoist").await)
}

/// « Web panel »: open (or close) one of the user's web apps beside the tile at `anchor`
/// (CSS pixels in the calling dock window). Async on purpose: it may create a window.
#[tauri::command]
pub async fn toggle_web_panel(app: AppHandle, window: tauri::WebviewWindow, url: String, anchor: [f64; 4], width: f64, height: f64) -> Result<bool, String> {
    let rect = crate::web_panel::Rect { x: anchor[0], y: anchor[1], w: anchor[2], h: anchor[3] };
    crate::web_panel::toggle(&app, &window, &url, rect, width, height)
}

// Google Calendar (clock flyout schedule): sign-in, the calendar list and per-calendar show/hide. Changes refresh
// the calendar feed so the bar's timeline follows at once.
#[tauri::command]
pub fn google_calendar_status(state: State<'_, AppState>) -> crate::providers::google_calendar::GoogleStatus {
    crate::providers::google_calendar::status(&state.db)
}

#[tauri::command]
pub async fn google_calendar_login(app: AppHandle) -> Result<(), String> {
    crate::providers::google_calendar::login(&app.state::<AppState>().db).await?;
    api_poller::refresh(&app, "calendar").await;
    Ok(())
}

/// The Daily Dashboard's client file, when that app is installed (Settings offers to reuse it).
#[tauri::command]
pub fn google_dashboard_client() -> Option<String> {
    crate::providers::google_calendar::dashboard_client_file().map(|p| p.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn import_google_client(state: State<'_, AppState>, path: Option<String>) -> Result<(), String> {
    crate::providers::google_calendar::import_client(&state.db, path.as_deref())
}

#[tauri::command]
pub async fn google_calendar_logout(app: AppHandle) -> Result<(), String> {
    crate::providers::google_calendar::logout(&app.state::<AppState>().db)?;
    api_poller::refresh(&app, "calendar").await;
    Ok(())
}

#[tauri::command]
pub async fn google_calendars(app: AppHandle) -> Result<Vec<crate::providers::google_calendar::GoogleCalendar>, String> {
    crate::providers::google_calendar::calendars(&app.state::<AppState>().db).await
}

#[tauri::command]
pub async fn set_google_calendar_shown(app: AppHandle, id: String, shown: bool) -> Result<(), String> {
    crate::providers::google_calendar::set_shown(&app.state::<AppState>().db, &id, shown)?;
    api_poller::refresh(&app, "calendar").await;
    Ok(())
}

#[tauri::command]
pub fn get_secret_names(state: State<'_, AppState>) -> Vec<String> {
    secrets::names(&state.db)
}

/// City auto-complete (Open-Meteo geocoding) for weather and prayer times.
#[tauri::command]
pub async fn geocode_city(query: String, language: String) -> Result<Vec<Value>, String> {
    api_poller::geocode(&query, &language).await
}

/// Mawaqit mosques matching `query` (or the mosque behind a pasted mawaqit.net link).
#[tauri::command]
pub async fn search_mawaqit_mosques(query: String) -> Result<Vec<Mosque>, String> {
    prayer_times::search(&api_poller::CLIENT, &query).await
}

/// Today's adhan + iqama times of one Mawaqit mosque.
#[tauri::command]
pub async fn fetch_mawaqit_timings(mosque_slug: String) -> Result<Value, String> {
    prayer_times::mawaqit_today(&api_poller::CLIENT, &mosque_slug).await
}

/// Native Windows toast (prayer alerts). Respects lucent's own « Ne pas déranger ».
#[tauri::command]
pub fn notify_native(app: AppHandle, state: State<'_, AppState>, title: String, body: String) -> Result<(), String> {
    use tauri_plugin_notification::NotificationExt;
    if state.settings.read().do_not_disturb || crate::meeting::quiet() {
        return Ok(());
    }
    app.notification().builder().title(title).body(body).show().map_err(|e| e.to_string())
}

/// Quick-add from the calendar flyout: a local event saved in SQLite and merged into the feed.
#[tauri::command]
pub async fn add_local_event(app: AppHandle, title: String, start: String, end: String) -> Result<(), String> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err("invalid event title".into());
    }
    let parse = |s: &str| chrono::DateTime::parse_from_rfc3339(s).map_err(|_| format!("invalid date '{s}'"));
    let (from, to) = (parse(&start)?, parse(&end)?);
    if to <= from {
        return Err("the event must end after it starts".into());
    }
    {
        let db = &app.state::<AppState>().db;
        let mut events = api_poller::local_events(db);
        events.push(serde_json::json!({
            "uid": format!("local-{}", chrono::Utc::now().timestamp_millis()),
            "title": title,
            "start": from.to_rfc3339(),
            "end": to.to_rfc3339(),
            "allDay": false,
            "location": null,
            "url": null,
            "calendar": "Herzbar",
        }));
        // Past events are pruned so the list stays small.
        let cutoff = chrono::Utc::now() - chrono::Duration::days(30);
        events.retain(|e| e["end"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).is_some_and(|d| d > cutoff));
        api_poller::save_local_events(db, &events)?;
    }
    api_poller::refresh(&app, "calendar").await;
    Ok(())
}

#[tauri::command]
pub async fn delete_local_event(app: AppHandle, uid: String) -> Result<(), String> {
    {
        let db = &app.state::<AppState>().db;
        let mut events = api_poller::local_events(db);
        events.retain(|e| e["uid"].as_str() != Some(uid.as_str()));
        api_poller::save_local_events(db, &events)?;
    }
    api_poller::refresh(&app, "calendar").await;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Layout, notes, todos
// ---------------------------------------------------------------------------------------------

/// Widgets introduced after a layout was first saved, added once (removing them afterwards sticks).
/// (kv flag, widget, span, insert before the first of these widgets present, else at the end)
const LAYOUT_MIGRATIONS: &[(&str, &str, &str, &[&str])] = &[
    ("layout_migration_volume", "volume", "1x1", &["clock"]),
    ("layout_migration_hidden_tray", "hidden-tray", "auto", &["clock"]),
    // Tiles Richard asked for (2026-12-09): on his bar once, by default (removing one afterwards sticks).
    ("layout_migration_todoist", "todoist", "2x1", &["hidden-tray", "status", "clock"]),
    ("layout_migration_claude_sessions", "claude-sessions", "1x1", &["hidden-tray", "status", "clock"]),
    ("layout_migration_syncfit", "syncfit", "1x1", &["hidden-tray", "status", "clock"]),
    // Richard, 2026-12-13: « i still don't see a meeting widget or now widget ». Back once (it no longer repeats the
    // top task while the Tasks tile is on the bar), left of the Tasks tile.
    ("layout_migration_now_back", "now", "2x1", &["todoist", "claude-sessions", "syncfit", "hidden-tray", "status", "clock"]),
    // Build 132, picked by Richard 2026-12-13: the health tile, in the right zone.
    ("layout_migration_health", "health", "1x1", &["hidden-tray", "status", "clock"]),
    // Richard, 2026-12-13: he removed Weather, then « changed my mind … weather stays on ». Back once.
    // Build 150 (Richard picked the focus score, 2026-12-14): the screen-time tile carries it. On his bar once.
    ("layout_migration_focus_score", "screen-time", "1x1", &["hidden-tray", "status", "clock"]),
    ("layout_migration_weather_back", "weather", "1x1", &["now", "todoist", "claude-sessions", "syncfit", "hidden-tray", "status", "clock"]),
];

/// Widgets removed once from existing layouts (re-adding them from the picker sticks).
/// Wi-Fi / Bluetooth / Focus now live in the Windows-button system menu.
/// One-time removals: once each, so a tile Richard adds back later stays. The Now slot (2.1.5-48 default) showed the
/// first task as a long line next to the Tasks tile; he wants only Tasks (2026-12-09).
/// The Codex tile build 169 added: its numbers ride on the Claude usage tile since 170.
const LAYOUT_REMOVALS: &[(&str, &str)] = &[("layout_remove_quick_toggles", "quick-toggles"), ("layout_remove_now_slot", "now"), ("layout_remove_codex_tile", "chatgpt")];

/// Tiles that make sense once per bar: a second copy is dropped on load, the first kept (Richard, 2026-12-09: « two
/// tasks widget showing, just show one »).
const SINGLE_INSTANCE: &[&str] = &["todoist", "now", "claude-sessions", "syncfit", "hidden-tray", "status", "clock", "keyboard", "apps", "start-button"];

/// Drop later copies of single-instance tiles; true when the layout changed.
pub fn dedupe_single(layout: &mut Vec<Value>) -> bool {
    let before = layout.len();
    let mut seen: Vec<String> = Vec::new();
    layout.retain(|i| {
        let Some(w) = i.get("widgetId").and_then(|w| w.as_str()) else { return true };
        if !SINGLE_INSTANCE.contains(&w) {
            return true;
        }
        if seen.iter().any(|s| s == w) {
            return false;
        }
        seen.push(w.to_string());
        true
    });
    layout.len() != before
}

/// Remove every instance of `widget_id`; true when the layout changed.
pub fn remove_widget(layout: &mut Vec<Value>, widget_id: &str) -> bool {
    let before = layout.len();
    layout.retain(|i| i.get("widgetId").and_then(|w| w.as_str()) != Some(widget_id));
    layout.len() != before
}

/// Widgets repositioned once (kv flag, widget, put just before this widget).
const LAYOUT_MOVES: &[(&str, &str, &str)] = &[
    // The hidden-icons chevron sits directly left of the clock / date tile.
    ("layout_move_hidden_tray_by_clock", "hidden-tray", "clock"),
];

/// Move `widget_id` directly before `anchor` when both are present; true when the layout changed.
pub fn move_widget_before(layout: &mut Vec<Value>, widget_id: &str, anchor: &str) -> bool {
    let pos = |l: &Vec<Value>, id: &str| l.iter().position(|i| i.get("widgetId").and_then(|w| w.as_str()) == Some(id));
    let (Some(from), Some(to)) = (pos(layout, widget_id), pos(layout, anchor)) else { return false };
    if from + 1 == to {
        return false;
    }
    let item = layout.remove(from);
    let to = pos(layout, anchor).unwrap_or(layout.len());
    layout.insert(to, item);
    true
}

/// Widgets that no longer exist (the open-apps box, the always-visible tray strip): dropped from
/// stored layouts.
const RETIRED_WIDGETS: &[&str] = &["open-apps", "system-tray"];

/// Remove retired widgets; true when the layout changed.
pub fn drop_retired(layout: &mut Vec<Value>) -> bool {
    let before = layout.len();
    layout.retain(|i| !i.get("widgetId").and_then(|w| w.as_str()).is_some_and(|w| RETIRED_WIDGETS.contains(&w)));
    layout.len() != before
}

/// Insert `widget_id` before the first `anchors` widget present (or at the end) unless the layout
/// already has it.
pub fn add_widget_once(layout: &mut Vec<Value>, widget_id: &str, span: &str, anchors: &[&str]) -> bool {
    if layout.iter().any(|item| item.get("widgetId").and_then(|w| w.as_str()) == Some(widget_id)) {
        return false;
    }
    let item = serde_json::json!({ "instanceId": format!("{widget_id}-default"), "widgetId": widget_id, "span": span });
    let id_of = |i: &Value| i.get("widgetId").and_then(|w| w.as_str()).map(str::to_string);
    let at = anchors
        .iter()
        .find_map(|a| layout.iter().position(|i| id_of(i).as_deref() == Some(*a)))
        .unwrap_or(layout.len());
    layout.insert(at, item);
    true
}

#[tauri::command]
pub fn get_layout(state: State<'_, AppState>) -> Option<Value> {
    let mut layout: Value = state.db.kv_get("layout").and_then(|json| serde_json::from_str(&json).ok())?;
    if let Some(items) = layout.as_array_mut() {
        let mut changed = drop_retired(items);
        changed |= dedupe_single(items);
        for (flag, widget) in LAYOUT_REMOVALS {
            if state.db.kv_get(flag).is_none() {
                changed |= remove_widget(items, widget);
                let _ = state.db.kv_set(flag, "1");
            }
        }
        for (flag, widget, span, anchors) in LAYOUT_MIGRATIONS {
            if state.db.kv_get(flag).is_none() {
                changed |= add_widget_once(items, widget, span, anchors);
                let _ = state.db.kv_set(flag, "1");
            }
        }
        for (flag, widget, anchor) in LAYOUT_MOVES {
            if state.db.kv_get(flag).is_none() {
                changed |= move_widget_before(items, widget, anchor);
                let _ = state.db.kv_set(flag, "1");
            }
        }
        if changed {
            if let Ok(json) = serde_json::to_string(&layout) {
                let _ = state.db.kv_set("layout", &json);
            }
        }
    }
    Some(layout)
}

#[tauri::command]
pub fn save_layout(app: AppHandle, window: WebviewWindow, state: State<'_, AppState>, layout: Value) -> Result<(), String> {
    if !layout.is_array() {
        return Err("layout must be an array".into());
    }
    let json = serde_json::to_string(&layout).map_err(|e| e.to_string())?;
    state.db.kv_set("layout", &json).map_err(|e| e.to_string())?;
    app.emit("layout:changed", serde_json::json!({ "source": window.label(), "layout": layout }))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_note(state: State<'_, AppState>, id: String) -> String {
    state.db.get_note(&id)
}

#[tauri::command]
pub fn save_note(state: State<'_, AppState>, id: String, content: String) -> Result<(), String> {
    state.db.save_note(&id, &content).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_todos(state: State<'_, AppState>, list: String) -> Result<Vec<Todo>, String> {
    state.db.list_todos(&list).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_todo(state: State<'_, AppState>, list: String, text: String) -> Result<Vec<Todo>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("todo text is empty".into());
    }
    state.db.add_todo(&list, text).map_err(|e| e.to_string())?;
    state.db.list_todos(&list).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_todo_done(state: State<'_, AppState>, list: String, id: i64, done: bool) -> Result<Vec<Todo>, String> {
    state.db.set_todo_done(id, done).map_err(|e| e.to_string())?;
    state.db.list_todos(&list).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_todo(state: State<'_, AppState>, list: String, id: i64) -> Result<Vec<Todo>, String> {
    state.db.delete_todo(id).map_err(|e| e.to_string())?;
    state.db.list_todos(&list).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn clear_done_todos(state: State<'_, AppState>, list: String) -> Result<Vec<Todo>, String> {
    state.db.clear_done_todos(&list).map_err(|e| e.to_string())?;
    state.db.list_todos(&list).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_call_switches_devices_and_puts_them_back() {
        let e = |v: &[(&str, bool)]| v.iter().map(|(i, d)| (i.to_string(), *d)).collect::<Vec<_>>();
        let at_desk = e(&[("laptop", true), ("headset", false)]);
        assert_eq!(call_switch(&at_desk, "headset"), Some(("laptop".into(), "headset".into())));
        assert_eq!(call_switch(&at_desk, ""), None);
        assert_eq!(call_switch(&at_desk, "laptop"), None);
        assert_eq!(call_switch(&e(&[("laptop", true)]), "headset"), None);
        let before = ("laptop".to_string(), "headset".to_string());
        let in_call = e(&[("laptop", false), ("headset", true)]);
        assert_eq!(call_restore(&in_call, &before), Some("laptop".into()));
        // He picked another device during the call: leave it.
        assert_eq!(call_restore(&e(&[("laptop", false), ("headset", false), ("airpods", true)]), &before), None);
        // The previous one is gone.
        assert_eq!(call_restore(&e(&[("headset", true)]), &before), None);
    }

    #[test]
    fn zoom_links_become_app_links_and_nothing_else_does() {
        assert_eq!(zoom_app_link("https://upenn.zoom.us/j/91234567890?pwd=AbC.123_x-y"), Some("zoommtg://upenn.zoom.us/join?action=join&confno=91234567890&pwd=AbC.123_x-y".into()));
        assert_eq!(zoom_app_link("https://zoom.us/j/123456789"), Some("zoommtg://zoom.us/join?action=join&confno=123456789".into()));
        // A password with anything odd is dropped, never passed on.
        assert_eq!(zoom_app_link("https://zoom.us/j/123456789?pwd=a%22b"), Some("zoommtg://zoom.us/join?action=join&confno=123456789".into()));
        assert_eq!(zoom_app_link("https://evilzoom.us/j/123456789"), None);
        assert_eq!(zoom_app_link("https://zoom.us.evil.com/j/123456789"), None);
        assert_eq!(zoom_app_link("https://zoom.us/my/richard"), None);
        assert_eq!(zoom_app_link("https://meet.google.com/abc-defg-hij"), None);
        assert_eq!(zoom_app_link("http://zoom.us/j/123456789"), None);
    }

    use super::*;

    #[test]
    fn a_second_tasks_tile_is_dropped_and_the_first_kept() {
        let mut layout: Vec<Value> = serde_json::from_str(
            r#"[{"instanceId":"t1","widgetId":"todoist","span":"2x1"},{"instanceId":"n1","widgetId":"notes","span":"1x1"},{"instanceId":"n2","widgetId":"notes","span":"1x1"},{"instanceId":"todoist-default","widgetId":"todoist","span":"2x1"},{"instanceId":"c","widgetId":"clock","span":"1x1"}]"#,
        )
        .unwrap();
        assert!(dedupe_single(&mut layout));
        let ids: Vec<&str> = layout.iter().map(|i| i["instanceId"].as_str().unwrap()).collect();
        assert_eq!(ids, ["t1", "n1", "n2", "c"]);
        assert!(!dedupe_single(&mut layout));
    }

    #[test]
    fn volume_widget_is_added_once_before_the_clock() {
        let mut layout: Vec<Value> = serde_json::from_str(r#"[{"instanceId":"a","widgetId":"apps","span":"auto"},{"instanceId":"c","widgetId":"clock","span":"1x1"}]"#).unwrap();
        assert!(add_widget_once(&mut layout, "volume", "1x1", &["clock"]));
        assert_eq!(layout[1]["widgetId"], "volume");
        assert_eq!(layout[2]["widgetId"], "clock");
        assert!(!add_widget_once(&mut layout, "volume", "1x1", &["clock"]));
        assert_eq!(layout.len(), 3);
        // The hidden-icons chevron lands just left of the volume widget.
        assert!(add_widget_once(&mut layout, "hidden-tray", "auto", &["volume", "clock"]));
        assert_eq!(layout[1]["widgetId"], "hidden-tray");
        assert_eq!(layout[2]["widgetId"], "volume");
        let mut no_clock: Vec<Value> = Vec::new();
        assert!(add_widget_once(&mut no_clock, "volume", "1x1", &["clock"]));
        assert_eq!(no_clock[0]["instanceId"], "volume-default");
    }

    #[test]
    fn hidden_tray_chevron_moves_next_to_the_clock_once() {
        let ids = |l: &Vec<Value>| l.iter().filter_map(|i| i["widgetId"].as_str().map(str::to_string)).collect::<Vec<_>>();
        let mut layout: Vec<Value> = serde_json::from_str(r#"[{"widgetId":"weather"},{"widgetId":"hidden-tray"},{"widgetId":"volume"},{"widgetId":"clock"}]"#).unwrap();
        assert!(move_widget_before(&mut layout, "hidden-tray", "clock"));
        assert_eq!(ids(&layout), ["weather", "volume", "hidden-tray", "clock"]);
        assert!(!move_widget_before(&mut layout, "hidden-tray", "clock"));
        // Clock first, or one of them missing.
        let mut first: Vec<Value> = serde_json::from_str(r#"[{"widgetId":"clock"},{"widgetId":"hidden-tray"}]"#).unwrap();
        assert!(move_widget_before(&mut first, "hidden-tray", "clock"));
        assert_eq!(ids(&first), ["hidden-tray", "clock"]);
        let mut none: Vec<Value> = serde_json::from_str(r#"[{"widgetId":"hidden-tray"}]"#).unwrap();
        assert!(!move_widget_before(&mut none, "hidden-tray", "clock"));
    }

    #[test]
    fn retired_widgets_are_dropped_from_stored_layouts() {
        let mut layout: Vec<Value> = serde_json::from_str(r#"[{"widgetId":"apps"},{"widgetId":"open-apps"},{"widgetId":"system-tray"},{"widgetId":"volume"}]"#).unwrap();
        assert!(drop_retired(&mut layout));
        let ids: Vec<&str> = layout.iter().filter_map(|i| i["widgetId"].as_str()).collect();
        assert_eq!(ids, ["apps", "volume"]);
        assert!(!drop_retired(&mut layout));
    }
}

// ---------------------------------------------------------------------------------------------
// Clipboard history
// ---------------------------------------------------------------------------------------------

/// Starts the listener on first use (a Clipboard widget mounted).
#[tauri::command]
pub fn clipboard_list(app: AppHandle) -> Result<Vec<clipboard::ClipView>, String> {
    clipboard::ensure_started(&app)?;
    Ok(clipboard::list())
}

/// "pasted" | "copied" (no window to paste into).
#[tauri::command]
pub async fn clipboard_paste(app: AppHandle, id: u64) -> Result<String, String> {
    clipboard::ensure_started(&app)?;
    blocking(move || clipboard::paste(id).map(str::to_string)).await
}

#[tauri::command]
pub fn clipboard_pin(id: u64, pinned: bool) -> Vec<clipboard::ClipView> {
    clipboard::set_pinned(id, pinned)
}

#[tauri::command]
pub fn clipboard_delete(id: u64) -> Vec<clipboard::ClipView> {
    clipboard::delete(id)
}

#[tauri::command]
pub fn clipboard_clear() -> Vec<clipboard::ClipView> {
    clipboard::clear()
}

// ---------------------------------------------------------------------------------------------
// Media seek + system monitor flyout
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub async fn media_seek(position_ms: i64) -> Result<(), String> {
    blocking(move || media_smtc::seek(position_ms)).await
}

#[tauri::command]
pub async fn clear_ram() -> Result<u64, String> {
    blocking(|| Ok(crate::win32::memory::trim_all_working_sets())).await
}

#[tauri::command]
pub async fn system_details() -> Result<telemetry::SystemDetails, String> {
    blocking(|| Ok(telemetry::details())).await
}

// ---------------------------------------------------------------------------------------------
// Microphone, top apps, recent files, sunrise / sunset
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub async fn mic_state() -> Result<crate::win32::microphone::MicState, String> {
    blocking(|| Ok(crate::win32::microphone::state())).await
}

#[tauri::command]
pub async fn mic_set_mute(muted: bool) -> Result<crate::win32::microphone::MicState, String> {
    blocking(move || crate::win32::microphone::set_mute(muted)).await
}

/// Contexts: how many screens are connected (two or more = at the desk).
#[tauri::command]
pub fn display_count(app: AppHandle) -> usize {
    app.available_monitors().map(|m| m.len()).unwrap_or(1)
}

/// Meeting mode: who holds the microphone and camera (the watcher's last read, else a fresh one).
#[tauri::command]
pub async fn call_state() -> Result<crate::win32::calls::CallState, String> {
    blocking(|| Ok(crate::win32::calls::current())).await
}

/// Build 118: press Zoom's own Mute/Unmute ("audio") or Start/Stop Video ("video") during a Zoom call. Unmuting in
/// Zoom also lifts Windows' mute, or Zoom would say « unmuted » while nobody hears him.
#[tauri::command]
pub async fn zoom_toggle(app: tauri::AppHandle, what: String) -> Result<crate::win32::calls::CallState, String> {
    blocking(move || {
        use crate::win32::zoom_ctl::{self, Kind};
        let kind = match what.as_str() {
            "audio" => Kind::Audio,
            "video" => Kind::Video,
            // Build 130: Share opens Zoom's picker, Leave opens Zoom's own confirmation.
            "share" | "leave" => {
                zoom_ctl::press(&what).inspect_err(|e| crate::win32::exit_log(&format!("zoom: {what} failed: {e}")))?;
                crate::win32::exit_log(&format!("zoom: pressed {what}"));
                return Ok(crate::win32::calls::current());
            }
            _ => return Err(format!("unknown Zoom control: {what}")),
        };
        let z = zoom_ctl::toggle(kind).inspect_err(|e| crate::win32::exit_log(&format!("zoom: toggle {what} failed: {e}")))?;
        crate::win32::exit_log(&format!("zoom: pressed {what}, now muted {:?} video {:?}", z.muted, z.video));
        if kind == Kind::Audio && z.muted == Some(false) && crate::win32::microphone::state().muted {
            let _ = crate::win32::microphone::set_mute(false);
            let _ = crate::win32::av_mixer::set_input_mute(false);
            let _ = app.emit("mic:muted", false);
        }
        Ok(crate::win32::calls::publish_zoom(&app, z))
    })
    .await
}

#[tauri::command]
pub async fn top_processes() -> Result<telemetry::TopProcesses, String> {
    blocking(|| Ok(telemetry::top_processes(5))).await
}

#[tauri::command]
pub async fn recent_files() -> Result<Vec<crate::win32::recent::RecentItem>, String> {
    blocking(|| Ok(crate::win32::recent::list(12))).await
}

#[tauri::command]
pub async fn open_recent(path: String) -> Result<(), String> {
    blocking(move || crate::win32::recent::open(&path)).await
}

/// One metric's history over a range (« minute », « hour », « day », « week », « month »): [ms, average] oldest first.
#[tauri::command]
pub fn metric_history(metric: String, range: String) -> Result<Vec<(i64, f64)>, String> {
    let range = crate::history::Range::parse(&range).ok_or_else(|| format!("unknown range '{range}'"))?;
    Ok(crate::history::query(&metric, range))
}

/// From the weather's place (the PC's location when that is on, else the city in Settings).
#[tauri::command]
pub async fn sun_times(state: State<'_, AppState>) -> Result<crate::providers::sun::SunTimes, String> {
    let providers = state.settings.read().providers.clone();
    let place = crate::providers::api_poller::weather_place(&providers).await;
    let (lat, lon) = (place.latitude, place.longitude);
    Ok(crate::providers::sun::sun_times(lat, lon, chrono::Local::now().date_naive()))
}

// ---------------------------------------------------------------------------------------------
// USB safe removal
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub async fn usb_drives() -> Result<Vec<crate::win32::usb::UsbDrive>, String> {
    blocking(|| Ok(crate::win32::usb::list())).await
}

#[tauri::command]
pub async fn usb_eject(id: String) -> Result<(), String> {
    blocking(move || crate::win32::usb::eject(&id)).await
}

// ---------------------------------------------------------------------------------------------
// Image frame
// ---------------------------------------------------------------------------------------------

/// Raw image bytes in the body (no JSON number array); `x-ext` = file extension, `x-replace` = the
/// file this one replaces (deleted once the new one is written). Returns the stored file name.
#[tauri::command]
pub fn media_frame_save(request: tauri::ipc::Request<'_>) -> Result<String, String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else { return Err("expected the image bytes".into()) };
    let header = |name: &str| request.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let replace = header("x-replace");
    crate::storage::media::save(&header("x-ext"), bytes, (!replace.is_empty()).then_some(replace.as_str()))
}

#[tauri::command]
pub fn media_frame_delete(name: String) {
    crate::storage::media::delete(&name);
}

// ---------------------------------------------------------------------------------------------
// Quick settings lists, virtual desktops, window / task actions
// ---------------------------------------------------------------------------------------------

/// Err("location") when Windows withholds SSIDs from desktop apps (24H2+ location privacy).
#[tauri::command]
pub async fn wifi_networks(rescan: bool) -> Result<Vec<crate::win32::wifi::WifiNetwork>, String> {
    blocking(move || crate::win32::wifi::list(rescan)).await
}

/// Err("password") for a secured network without a saved Windows profile (the UI opens Windows' page).
#[tauri::command]
pub async fn wifi_connect(ssid: String) -> Result<(), String> {
    blocking(move || crate::win32::wifi::connect(&ssid)).await
}

/// A secured network's password typed in Herzbar's Wi-Fi list (Windows saves the profile, as its own menu does).
#[tauri::command]
pub async fn wifi_connect_with_key(ssid: String, key: String) -> Result<(), String> {
    blocking(move || crate::win32::wifi::connect_with_key(&ssid, &key)).await
}

/// Captive-portal check (net_probe): "online" | "portal" | "offline".
#[tauri::command]
pub async fn network_reach() -> crate::net_probe::Reach {
    use crate::net_probe::Reach;
    let mut reach = crate::net_probe::check().await;
    // A network that drops the request instead of answering it: Windows may still know that a sign-in is missing.
    if reach == Reach::Offline && blocking(|| Ok(crate::win32::telemetry::wifi_access() == Some("signIn"))).await.unwrap_or(false) {
        reach = Reach::Portal;
    }
    // One log line per change, no network name.
    static LAST: parking_lot::Mutex<Option<Reach>> = parking_lot::Mutex::new(None);
    if LAST.lock().replace(reach) != Some(reach) {
        crate::win32::exit_log(&format!("wifi: check says {reach:?}"));
    }
    reach
}

#[tauri::command]
pub async fn wifi_disconnect() -> Result<(), String> {
    blocking(crate::win32::wifi::disconnect).await
}

/// Connected accessories at or under 20% (build 160), as [name, percent].
#[tauri::command]
pub fn accessories_low() -> Vec<(String, u8)> {
    crate::win32::bluetooth::low_now()
}

#[tauri::command]
pub async fn bluetooth_devices() -> Result<Vec<crate::win32::bluetooth::BtDevice>, String> {
    blocking(crate::win32::bluetooth::devices).await
}

/// Unpaired Bluetooth devices seen nearby during a short scan (about 6 s).
#[tauri::command]
pub async fn bluetooth_nearby() -> Result<Vec<crate::win32::bluetooth::BtDevice>, String> {
    blocking(crate::win32::bluetooth::nearby).await
}

/// Pairs a nearby Bluetooth device (Quick Toggles / Start menu list).
#[tauri::command]
pub async fn bluetooth_pair(id: String) -> Result<(), String> {
    blocking(move || crate::win32::bluetooth::pair(&id)).await
}

/// Connect (`true`) or disconnect a paired Bluetooth audio device; `Err("not-audio")` for other kinds.
#[tauri::command]
pub async fn bluetooth_audio_connect(id: String, connect: bool) -> Result<u32, String> {
    blocking(move || crate::win32::bluetooth::set_audio_connected(&id, connect)).await
}

#[tauri::command]
pub async fn virtual_desktops() -> Result<crate::win32::desktops::Desktops, String> {
    blocking(|| Ok(crate::win32::desktops::list())).await
}

/// `index` = go to that desktop; `step` = -1 / +1; neither = a new desktop.
#[tauri::command]
pub async fn switch_desktop(index: Option<usize>, step: Option<i32>) -> Result<crate::win32::desktops::Desktops, String> {
    blocking(move || match (index, step) {
        (Some(i), _) => crate::win32::desktops::switch_to(i),
        (None, Some(d)) => crate::win32::desktops::step(d),
        (None, None) => crate::win32::desktops::create().map(|()| crate::win32::desktops::list()),
    })
    .await
}

/// Preview card buttons: "minimize" | "maximize" (toggle).
#[tauri::command]
pub async fn app_window_command(hwnd: i64, action: String) -> Result<(), String> {
    blocking(move || crate::win32::tasks::window_command(hwnd, &action)).await
}

/// Live DWM thumbnails in the dock for the open preview card (`items`: window + CSS rect); [] removes them.
#[tauri::command]
pub fn set_live_thumbnails(app: AppHandle, window: WebviewWindow, items: Vec<(i64, [f64; 4])>, css_width: f64) -> Result<(), String> {
    let dest = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
    let on = app.state::<AppState>().settings.read().live_thumbnails;
    // While DWM settles after a resume / unlock, the still image shows instead of a live thumbnail.
    let live = on && !crate::win32::dwm_guard::quiet();
    crate::win32::window_previews::set_live(dest, css_width, if live { items } else { Vec::new() })
}

#[tauri::command]
pub async fn hung_apps() -> Result<Vec<crate::win32::tasks::HungApp>, String> {
    blocking(|| Ok(crate::win32::tasks::hung_apps())).await
}

/// Ends a not-responding app; the UI asks for confirmation first.
#[tauri::command]
pub async fn end_hung_app(pid: u32) -> Result<(), String> {
    blocking(move || crate::win32::tasks::end_task(pid)).await
}

/// Dock right-click « Signaler un bug »: snapshot now, then Settings › Signaler un bug.
#[tauri::command]
pub async fn open_bug_report(app: AppHandle) -> Result<(), String> {
    blocking(move || {
        crate::diagnostics::open_report(&app, "menu");
        Ok(())
    })
    .await
}

/// « Signaler un bug »: the sanitized state snapshot Settings shows (the one the hotkey or the dock menu just took,
/// else a fresh one).
#[tauri::command]
pub async fn bug_report_snapshot(app: AppHandle) -> Result<Value, String> {
    blocking(move || Ok(crate::diagnostics::snapshot_for_page(&app, "settings"))).await
}

/// Saves the finished report (Markdown) to Downloads, masked again, and shows it in Explorer. Returns its path.
#[tauri::command]
pub async fn save_bug_report(report: String) -> Result<String, String> {
    if report.len() > 2_000_000 {
        return Err("report too large".into());
    }
    blocking(move || crate::diagnostics::save(&report)).await
}

/// A page's error or warning, kept for the next bug report (last 50, never sent anywhere).
#[tauri::command]
pub fn report_client_error(window: WebviewWindow, level: String, message: String) {
    let level = if level == "warn" { "warn" } else { "error" };
    crate::diagnostics::note(window.label(), level, &message);
}

/// A click / menu choice / flyout in a page, for the bug report's activity trail (memory only).
#[tauri::command]
pub fn report_action(window: WebviewWindow, what: String) {
    crate::diagnostics::action(window.label(), &what);
}

/// « Fin de tâche » on a dock icon: ends the processes of those listed windows; the UI asks for confirmation first.
#[tauri::command]
pub async fn end_app_task(hwnds: Vec<i64>) -> Result<(), String> {
    blocking(move || crate::win32::tasks::end_app(&hwnds)).await
}

/// One screen of the « Arrange windows » popup: its work area (above the bar) in physical pixels.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArrangeScreen {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub primary: bool,
    /// 1.0 = 100 %.
    pub scale: f64,
}

fn arrange_screen_list(app: &AppHandle) -> Vec<ArrangeScreen> {
    let primary = app.primary_monitor().ok().flatten().map(|m| (m.position().x, m.position().y));
    let mut list: Vec<ArrangeScreen> = app
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let work = m.work_area();
            ArrangeScreen {
                name: m.name().cloned().unwrap_or_else(|| format!("screen-{i}")),
                x: work.position.x,
                y: work.position.y,
                width: work.size.width as i32,
                height: work.size.height as i32,
                primary: primary == Some((m.position().x, m.position().y)),
                scale: m.scale_factor(),
            }
        })
        .collect();
    list.sort_by_key(|s| (s.x, s.y));
    list
}

#[tauri::command]
pub async fn arrange_screens(app: AppHandle) -> Vec<ArrangeScreen> {
    arrange_screen_list(&app)
}

/// The bar's Start button, when it stands for Windows' own Start menu (`nativeStart`).
#[tauri::command]
pub async fn open_native_start() -> Result<(), String> {
    blocking(crate::win32::desktops::open_start).await
}

/// The arranged group for the popup and the bar's menu: its windows and the key that summons it.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArrangeGroup {
    pub hwnds: Vec<i64>,
    pub hotkey: String,
}

#[tauri::command]
pub async fn arrange_group() -> Result<ArrangeGroup, String> {
    blocking(|| Ok(ArrangeGroup { hwnds: crate::win32::tile::group().into_iter().map(|h| h as i64).collect(), hotkey: crate::win32::sentinel::group_hotkey().to_string() })).await
}

/// Bring the arranged group to the front; resolves to how many windows came up.
#[tauri::command]
pub async fn arrange_group_summon() -> Result<usize, String> {
    blocking(crate::win32::tile::summon).await
}

/// Window layouts per display setup (build 191): every setup seen so far, the connected one first.
#[tauri::command]
pub async fn setup_layouts_list(app: AppHandle) -> Result<Vec<crate::win32::setup_layouts::Setup>, String> {
    blocking(move || Ok(crate::win32::setup_layouts::list(&app.state::<AppState>().db))).await
}

#[tauri::command]
pub async fn setup_layouts_set(app: AppHandle, key: String, enabled: bool) -> Result<(), String> {
    crate::win32::setup_layouts::set_enabled(&app.state::<AppState>().db, &key, enabled)
}

/// « Tidy now »: (windows placed, windows open, desktop icons put in a grid when `icons` and they can be moved).
#[tauri::command]
pub async fn setup_layouts_tidy(app: AppHandle, icons: Option<bool>) -> Result<(usize, usize, Option<usize>), String> {
    blocking(move || Ok(crate::win32::setup_layouts::tidy_all(&app.state::<AppState>().db, icons.unwrap_or(false)))).await
}

/// Puts the desktop icons back where they were before the last « Tidy now ».
#[tauri::command]
pub async fn setup_layouts_undo_icons(app: AppHandle) -> Result<usize, String> {
    blocking(move || crate::win32::setup_layouts::undo_icon_tidy(&app.state::<AppState>().db)).await
}

/// The smallest visible size each window accepts (`[hwnd, width, height, scale]`), so the popup can say which
/// frames are too narrow before anything moves. Windows that do not answer are left out.
#[tauri::command]
pub async fn arrange_min_sizes(hwnds: Vec<i64>) -> Result<Vec<(i64, i32, i32, f64)>, String> {
    blocking(move || Ok(hwnds.into_iter().take(64).filter_map(|h| crate::win32::tile::min_size(h as isize).map(|(w, ht, s)| (h, w, ht, s))).collect())).await
}

/// One window onto one frame: a cell (or a span of cells) of a grid over a screen's work area.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArrangePlacement {
    pub hwnd: i64,
    pub screen: String,
    pub cols: i32,
    pub rows: i32,
    pub col: i32,
    pub row: i32,
    pub col_span: i32,
    pub row_span: i32,
}

/// « Arrange windows » → Apply: every chosen window moves onto its frame. Returns how many were placed.
#[tauri::command]
pub async fn arrange_apply(app: AppHandle, state: State<'_, AppState>, placements: Vec<ArrangePlacement>, together: Option<bool>) -> Result<usize, String> {
    let screens = arrange_screen_list(&app);
    let mut targets = Vec::new();
    for p in &placements {
        let screen = screens.iter().find(|s| s.name == p.screen).ok_or("a screen in this layout is no longer connected")?;
        let work = (screen.x, screen.y, screen.x + screen.width, screen.y + screen.height);
        let rect = crate::win32::tile::cell(work, (p.cols, p.rows), (p.col, p.row), (p.col_span, p.row_span)).ok_or("a frame lies outside its grid")?;
        targets.push((p.hwnd as isize, rect, rect == work));
    }
    if targets.is_empty() {
        return Err("no window is on a frame yet".into());
    }
    // The arranged windows are a group from now on: Alt+Tab to one brings the others up behind it. Kept across
    // Herzbar updates (the windows outlive it); `together: false` turns it off.
    let group: Vec<isize> = if together.unwrap_or(true) { targets.iter().map(|t| t.0).collect() } else { Vec::new() };
    let _ = state.db.kv_set("arrange_group", &serde_json::to_string(&group.iter().map(|h| *h as i64).collect::<Vec<i64>>()).unwrap_or_default());
    crate::win32::tile::set_group(group);
    blocking(move || {
        let placed = crate::win32::tile::place(&targets);
        crate::win32::exit_log(&format!("arrange: {placed} of {} windows placed", targets.len()));
        Ok(placed)
    })
    .await
}

#[tauri::command]
pub async fn launch_app_admin(path: String) -> Result<(), String> {
    blocking(move || {
        check_target(&path)?;
        if path.to_ascii_lowercase().ends_with(".url") {
            return Err("internet shortcuts cannot run as administrator".into());
        }
        apps_enum::launch_elevated(&path)
    })
    .await
}

/// Uninstall a launcher entry (confirmed in the UI): "started" (its uninstaller runs), "removed" (packaged app gone)
/// or "settings" (no uninstaller found, Windows' installed-apps page opened).
#[tauri::command]
pub async fn uninstall_app(path: String, name: String) -> Result<String, String> {
    use crate::win32::uninstall::{Outcome, uninstall};
    blocking(move || {
        check_target(&path)?;
        if path.to_ascii_lowercase().ends_with(".url") {
            return Err("internet shortcuts have no uninstaller".into());
        }
        uninstall(&path, &name).map(|o| match o {
            Outcome::Started => "started",
            Outcome::Removed => "removed",
            Outcome::Settings => "settings",
        }
        .to_string())
    })
    .await
}

/// Profiles of the browser behind a dock icon (Chrome, Edge, Brave); empty for any other app.
#[tauri::command]
pub async fn browser_profiles(path: String) -> Result<Vec<apps_enum::BrowserProfile>, String> {
    blocking(move || {
        check_target(&path)?;
        Ok(apps_enum::browser_profiles(&path))
    })
    .await
}

/// A browser window in one of its profiles, or in a new profile (`profile` None) to sign in with another account.
#[tauri::command]
pub async fn launch_browser_profile(path: String, profile: Option<String>) -> Result<(), String> {
    blocking(move || {
        check_target(&path)?;
        apps_enum::launch_browser_profile(&path, profile)
    })
    .await
}

/// Jump list « Récents »: recent files that open with this app.
#[tauri::command]
pub async fn app_recent_files(exe: String) -> Result<Vec<crate::win32::recent::RecentItem>, String> {
    blocking(move || Ok(crate::win32::tasks::recent_for_app(&exe, 8))).await
}

// ---------------------------------------------------------------------------------------------
// File shelf (« Étagère »): paths held in kv.file_shelf
// ---------------------------------------------------------------------------------------------

const SHELF_KEY: &str = "file_shelf";
const SHELF_MAX: usize = 64;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfItem {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

fn shelf_paths(state: &AppState) -> Vec<String> {
    state.db.kv_get(SHELF_KEY).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
}

fn shelf_view(state: &AppState) -> Vec<ShelfItem> {
    shelf_paths(state)
        .into_iter()
        .filter_map(|path| {
            let p = std::path::Path::new(&path);
            let meta = std::fs::metadata(p).ok()?;
            Some(ShelfItem { name: p.file_name().and_then(|n| n.to_str()).unwrap_or(&path).to_string(), is_dir: meta.is_dir(), path })
        })
        .collect()
}

fn shelf_save(state: &AppState, paths: &[String]) -> Result<Vec<ShelfItem>, String> {
    state.db.kv_set(SHELF_KEY, &serde_json::to_string(paths).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(shelf_view(state))
}

/// Each file is looked at, which waits on a sleeping disk or an unreachable network drive: never on the main thread.
/// One change at a time, so two quick ones both stay.
async fn shelf<T: Send + 'static>(app: AppHandle, f: impl FnOnce(&AppState) -> Result<T, String> + Send + 'static) -> Result<T, String> {
    static ONE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    blocking(move || {
        let _one = ONE.lock();
        f(&app.state::<AppState>())
    })
    .await
}

#[tauri::command]
pub async fn shelf_list(app: AppHandle) -> Result<Vec<ShelfItem>, String> {
    shelf(app, |state| Ok(shelf_view(state))).await
}

/// Files dropped on the shelf tile: existing local paths only, newest first, at most 64 kept.
#[tauri::command]
pub async fn shelf_add(app: AppHandle, paths: Vec<String>) -> Result<Vec<ShelfItem>, String> {
    shelf(app, move |state| {
        let mut all = shelf_paths(state);
        for p in paths.into_iter().take(SHELF_MAX) {
            if app_search::is_local_path(&p) && std::path::Path::new(&p).exists() {
                all.retain(|x| !x.eq_ignore_ascii_case(&p));
                all.insert(0, p);
            }
        }
        all.truncate(SHELF_MAX);
        shelf_save(state, &all)
    })
    .await
}

/// `path` = None clears the shelf (the files themselves are never touched).
#[tauri::command]
pub async fn shelf_remove(app: AppHandle, path: Option<String>) -> Result<Vec<ShelfItem>, String> {
    shelf(app, move |state| {
        let mut all = shelf_paths(state);
        match path {
            Some(p) => all.retain(|x| !x.eq_ignore_ascii_case(&p)),
            None => all.clear(),
        }
        shelf_save(state, &all)
    })
    .await
}

/// Folder -> Explorer; programs / scripts -> revealed, never run; other files -> default app.
#[tauri::command]
pub async fn shelf_open(app: AppHandle, path: String) -> Result<(), String> {
    let listed = shelf_paths(&app.state::<AppState>()).iter().any(|x| x.eq_ignore_ascii_case(&path));
    if !listed {
        return Err("this file is no longer on the shelf".into());
    }
    blocking(move || {
        if std::path::Path::new(&path).is_dir() {
            apps_enum::shell_open("explorer.exe", Some(&format!("\"{path}\"")))
        } else if crate::win32::recent::runs_code(&path) {
            apps_enum::shell_open("explorer.exe", Some(&format!("/select,\"{path}\"")))
        } else {
            apps_enum::shell_open(&path, None)
        }
    })
    .await
}

/// Puts shelf files on the clipboard as files (paste them in Explorer or any app). None = the whole shelf.
#[tauri::command]
pub fn shelf_copy(state: State<'_, AppState>, path: Option<String>) -> Result<(), String> {
    let all: Vec<String> = shelf_view(&state).into_iter().map(|i| i.path).filter(|p| path.as_ref().is_none_or(|x| x.eq_ignore_ascii_case(p))).collect();
    if all.is_empty() {
        return Err("nothing to copy".into());
    }
    clipboard::copy_files(&all)
}

// ---------------------------------------------------------------------------------------------
// Recipes (.lucent-recipe.json)
// ---------------------------------------------------------------------------------------------

/// "My Setup!" -> "My Setup" (letters, digits, space, - and _ only; at most 60 characters).
pub fn recipe_file_name(name: &str) -> String {
    let clean: String = name.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).take(60).collect();
    let clean = clean.trim();
    if clean.is_empty() { "recipe".into() } else { clean.to_string() }
}

/// Writes the recipe (a JSON object, <= 256 KB) to `%APPDATA%\lucent\recipes\` and shows it in Explorer.
#[tauri::command]
pub async fn export_recipe(name: String, recipe: Value) -> Result<String, String> {
    blocking(move || {
        if !recipe.is_object() {
            return Err("a recipe is a JSON object".into());
        }
        let text = serde_json::to_string_pretty(&recipe).map_err(|e| e.to_string())?;
        if text.len() > 256 * 1024 {
            return Err("this recipe is too large".into());
        }
        let dir = crate::storage::db::data_dir().join("recipes");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.lucent-recipe.json", recipe_file_name(&name)));
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
        let shown = path.to_string_lossy().to_string();
        let _ = apps_enum::shell_open("explorer.exe", Some(&format!("/select,\"{shown}\"")));
        Ok(shown)
    })
    .await
}

#[cfg(test)]
mod upgrade_tests {
    use super::recipe_file_name;

    #[test]
    fn recipe_names_become_safe_file_names() {
        assert_eq!(recipe_file_name("My Setup!"), "My Setup");
        assert_eq!(recipe_file_name("..\\..\\evil"), "evil");
        assert_eq!(recipe_file_name("   "), "recipe");
        assert_eq!(recipe_file_name(&"x".repeat(80)).chars().count(), 60);
    }
}

// ---------------------------------------------------------------- « Audio & Video » page, Audio tab

#[tauri::command]
pub async fn av_mixer_state() -> Result<crate::win32::av_mixer::MixerState, String> {
    blocking(crate::win32::av_mixer::state).await
}

#[tauri::command]
pub async fn av_set_balance(balance: i32) -> Result<(), String> {
    blocking(move || crate::win32::av_mixer::set_balance(balance)).await
}

#[tauri::command]
pub async fn av_set_input_device(id: String) -> Result<(), String> {
    blocking(move || crate::win32::av_mixer::set_input_device(&id)).await
}

#[tauri::command]
pub async fn av_set_input_volume(volume: u32) -> Result<(), String> {
    blocking(move || crate::win32::av_mixer::set_input_volume(volume)).await
}

#[tauri::command]
pub async fn av_set_input_mute(muted: bool) -> Result<(), String> {
    blocking(move || crate::win32::av_mixer::set_input_mute(muted)).await
}

#[tauri::command]
pub async fn av_set_listen(on: bool) -> Result<(), String> {
    blocking(move || crate::win32::av_mixer::set_listen(on)).await
}

/// `device`: an output id, or null for Windows' default.
#[tauri::command]
pub async fn av_set_app_route(pids: Vec<u32>, device: Option<String>) -> Result<(), String> {
    blocking(move || crate::win32::av_mixer::set_app_route(&pids, device.as_deref())).await
}

#[tauri::command]
pub async fn av_set_ducking(mode: u32) -> Result<(), String> {
    blocking(move || crate::win32::av_mixer::set_ducking(mode)).await
}

/// The Audio tab is open (heartbeat every few seconds) or closed: live meters on `av:levels`.
#[tauri::command]
pub fn av_levels_subscribe(app: AppHandle, window: WebviewWindow, on: bool) {
    crate::win32::av_mixer::subscribe(&app, window.label(), on);
}

// ---------------------------------------------------------------- « Audio & Video » page, Video tab (displays)

#[tauri::command]
pub async fn displays_state() -> Result<crate::win32::displays::DisplaysState, String> {
    blocking(|| Ok(crate::win32::displays::state())).await
}

/// Resolution + refresh (0 keeps the driver's choice). Undone after 15 s unless `display_confirm`.
#[tauri::command]
pub async fn display_set_mode(device: String, width: u32, height: u32, refresh: u32) -> Result<(), String> {
    blocking(move || crate::win32::displays::set_mode(&device, width, height, refresh)).await
}

#[tauri::command]
pub async fn display_set_orientation(device: String, orientation: u32) -> Result<(), String> {
    blocking(move || crate::win32::displays::set_orientation(&device, orientation)).await
}

/// "extend" | "clone" | "internal" | "external" (Win+P).
#[tauri::command]
pub async fn display_set_topology(topology: String) -> Result<(), String> {
    blocking(move || crate::win32::displays::set_topology(&topology)).await
}

/// Slide display `b` along the edge it shares with `a` until the two marked pixels meet (undoes itself unless confirmed).
#[tauri::command]
pub async fn display_align(a: String, b: String, mark_a: i32, mark_b: i32) -> Result<(), String> {
    blocking(move || crate::win32::displays::align(&a, &b, mark_a, mark_b)).await
}

/// « Arrange displays »: (device, x, y) for each display he moved in the diagram. Undone in 15 s unless kept.
#[tauri::command]
pub async fn display_arrange(places: Vec<(String, i32, i32)>) -> Result<(), String> {
    blocking(move || crate::win32::displays::arrange(&places)).await
}

#[tauri::command]
pub async fn display_set_primary(device: String) -> Result<(), String> {
    blocking(move || crate::win32::displays::set_primary(&device)).await
}

#[tauri::command]
pub async fn display_set_hdr(device: String, on: bool) -> Result<(), String> {
    blocking(move || crate::win32::displays::set_hdr(&device, on)).await
}

/// Turns one monitor off as a display (undone in 15 s unless kept).
#[tauri::command]
pub async fn display_detach(device: String) -> Result<(), String> {
    blocking(move || crate::win32::displays::detach(&device)).await
}

/// Keeps the last display change, and remembers the layout for this set of displays.
#[tauri::command]
pub async fn display_confirm(state: State<'_, AppState>) -> Result<(), String> {
    crate::win32::displays::confirm();
    let now = blocking(|| Ok(crate::win32::displays::layout_snapshot())).await?;
    let displays: Vec<crate::win32::displays::SavedDisplay> = now.into_iter().map(|(_, d)| d).collect();
    if displays.len() > 1 {
        let mut all: serde_json::Map<String, Value> = state.db.kv_get("display_layouts").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        all.insert(crate::win32::displays::layout_key(&displays), serde_json::to_value(&displays).map_err(|e| e.to_string())?);
        let _ = state.db.kv_set("display_layouts", &Value::Object(all).to_string());
    }
    Ok(())
}

fn saved_layout(state: &State<'_, AppState>, now: &[(String, crate::win32::displays::SavedDisplay)]) -> Option<Vec<crate::win32::displays::SavedDisplay>> {
    let all: serde_json::Map<String, Value> = state.db.kv_get("display_layouts").and_then(|j| serde_json::from_str(&j).ok())?;
    let displays: Vec<crate::win32::displays::SavedDisplay> = now.iter().map(|(_, d)| d.clone()).collect();
    serde_json::from_value(all.get(&crate::win32::displays::layout_key(&displays))?.clone()).ok()
}

/// True when a layout is remembered for the displays connected now and it differs from how they sit.
#[tauri::command]
pub async fn display_layout_saved(state: State<'_, AppState>) -> Result<bool, String> {
    let now = blocking(|| Ok(crate::win32::displays::layout_snapshot())).await?;
    Ok(saved_layout(&state, &now).is_some_and(|saved| crate::win32::displays::restore_plan(&now, &saved).is_some()))
}

/// Puts the remembered layout back (undoes itself unless confirmed).
#[tauri::command]
pub async fn display_layout_restore(state: State<'_, AppState>) -> Result<(), String> {
    let now = blocking(|| Ok(crate::win32::displays::layout_snapshot())).await?;
    let saved = saved_layout(&state, &now).ok_or("no layout is saved for these displays")?;
    blocking(move || crate::win32::displays::restore(&saved)).await
}

/// The guide lines for lining `b` up with `a`, shown at these marks (none: the middle of the shared edge).
#[tauri::command]
pub async fn display_align_guides(app: AppHandle, a: String, b: String, mark_a: Option<i32>, mark_b: Option<i32>) -> Result<crate::win32::displays::AlignPair, String> {
    let pair = blocking(move || crate::win32::displays::align_pair(&a, &b, mark_a.zip(mark_b))).await?;
    let lines = pair.lines.map(|[x, y, w, h]| crate::win32::display_align::Rect { x, y, w, h });
    let page = app.clone();
    app.run_on_main_thread(move || {
        crate::win32::align_guides::show(lines, move |by| {
            let _ = page.emit("align:dragged", by);
        })
    })
    .map_err(|e| e.to_string())?;
    Ok(pair)
}

#[tauri::command]
pub fn display_align_guides_hide(app: AppHandle) {
    let _ = app.run_on_main_thread(crate::win32::align_guides::hide);
}

#[tauri::command]
pub async fn display_revert() -> Result<(), String> {
    blocking(|| {
        crate::win32::displays::revert();
        Ok(())
    })
    .await
}

// ---------------------------------------------------------------- portable settings (export / import)

#[tauri::command]
pub fn web_state_get(state: State<'_, AppState>) -> crate::storage::portable::WebState {
    crate::storage::portable::web_state(&state.db)
}

#[tauri::command]
pub fn web_state_set(state: State<'_, AppState>, items: serde_json::Map<String, Value>) -> Result<(), String> {
    crate::storage::portable::set_web_state(&state.db, items)
}

#[tauri::command]
pub fn web_state_ack(state: State<'_, AppState>) {
    crate::storage::portable::ack_web_state(&state.db);
}

/// Writes « Herzbar settings <date>.json » into Documents\Herzbar (OneDrive carries it to the next PC) and shows it.
#[tauri::command]
pub fn settings_export(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    let now = chrono::Local::now();
    let doc = crate::storage::portable::bundle(&state.db, &app.package_info().version.to_string(), &now.to_rfc3339());
    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    let dir = documents_dir().join("Herzbar");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("Herzbar settings {}.json", now.format("%Y-%m-%d %H%M")));
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    let shown = path.to_string_lossy().to_string();
    let _ = apps_enum::shell_open("explorer.exe", Some(&format!("/select,\"{shown}\"")));
    Ok(shown)
}

/// Loads an exported file (its text, read by the page), then restarts Herzbar so every window and setting reloads.
#[tauri::command]
pub fn settings_import(app: AppHandle, state: State<'_, AppState>, text: String) -> Result<(), String> {
    if text.len() > 8 * 1024 * 1024 {
        return Err("this file is too large to be a Herzbar settings file".into());
    }
    crate::storage::portable::import(&state.db, &text)?;
    crate::win32::exit_log("settings imported: restarting");
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(600));
        handle.restart();
    });
    Ok(())
}

fn documents_dir() -> std::path::PathBuf {
    use windows::Win32::UI::Shell::{FOLDERID_Documents, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
            if !s.is_empty() {
                return std::path::PathBuf::from(s);
            }
        }
    }
    std::env::var_os("USERPROFILE").map(|u| std::path::PathBuf::from(u).join("Documents")).unwrap_or_else(crate::storage::db::data_dir)
}

// ------------------------------------------------------------------ quiet updates (self_update)

#[tauri::command]
pub fn updates_state() -> crate::self_update::UpdateState {
    crate::self_update::state()
}

#[tauri::command]
pub fn updates_install(app: AppHandle) -> Result<(), String> {
    crate::self_update::install(&app)
}

#[tauri::command]
pub fn updates_check() {
    crate::self_update::request();
}

#[tauri::command]
pub fn updates_set_quiet(app: AppHandle, on: bool) -> Result<bool, String> {
    crate::self_update::set_quiet(&app, on)?;
    Ok(crate::self_update::quiet(&app))
}

// ------------------------------------------------------------------ monitor controls (DDC/CI, build 104)

#[tauri::command]
pub async fn monitor_details(id: String) -> Result<crate::win32::monitor_controls::Details, String> {
    blocking(move || crate::win32::monitor_controls::details(&id)).await
}

#[tauri::command]
pub async fn monitor_set_contrast(id: String, percent: u32) -> Result<(), String> {
    blocking(move || crate::win32::monitor_controls::set_contrast(&id, percent)).await
}

#[tauri::command]
pub async fn monitor_set_input(id: String, code: u8) -> Result<(), String> {
    blocking(move || crate::win32::monitor_controls::set_input(&id, code)).await
}

#[tauri::command]
pub fn brightness_schedule_get(app: AppHandle) -> crate::win32::monitor_controls::Schedule {
    crate::win32::monitor_controls::schedule(&app)
}

#[tauri::command]
pub fn brightness_schedule_set(app: AppHandle, schedule: crate::win32::monitor_controls::Schedule) -> Result<crate::win32::monitor_controls::Schedule, String> {
    crate::win32::monitor_controls::set_schedule(&app, schedule)
}

// ---------------------------------------------------------------------------------------------- sticky notes

#[tauri::command]
pub fn sticky_list(app: AppHandle) -> Vec<crate::stickies::Sticky> {
    crate::stickies::load(&app)
}

#[tauri::command]
pub async fn sticky_save(app: AppHandle, note: crate::stickies::Sticky) -> Result<Vec<crate::stickies::Sticky>, String> {
    blocking(move || crate::stickies::save(&app, note)).await
}

#[tauri::command]
pub async fn sticky_delete(app: AppHandle, id: String) -> Result<Vec<crate::stickies::Sticky>, String> {
    crate::stickies::delete(&app, &id)
}

#[tauri::command]
pub async fn sticky_set_pinned(app: AppHandle, id: String, pinned: bool) -> Result<Vec<crate::stickies::Sticky>, String> {
    crate::stickies::set_pinned(&app, &id, pinned)
}

/// Notes deleted in the last 7 days.
#[tauri::command]
pub async fn sticky_trash(app: AppHandle) -> Vec<crate::stickies::Trashed> {
    crate::stickies::trash(&app)
}

#[tauri::command]
pub async fn sticky_untrash(app: AppHandle, id: String) -> Result<Vec<crate::stickies::Sticky>, String> {
    crate::stickies::untrash(&app, &id)
}

/// Lines the desktop notes up along the right edge of the main screen.
#[tauri::command]
pub async fn sticky_stack(app: AppHandle) -> usize {
    crate::stickies::stack(&app)
}

/// On the desktop in its own window (`out`), or back in the bar only.
#[tauri::command]
pub async fn sticky_set_out(app: AppHandle, id: String, out: bool) -> Result<Vec<crate::stickies::Sticky>, String> {
    crate::stickies::set_out(&app, &id, out)
}

/// Health tile: free and total GB of the system drive (one call, no sampling).
#[tauri::command]
pub fn health_note(kinds: Vec<String>) {
    // Kinds only (« sync », « disk », …): no folder names or paths reach the log.
    let kinds: Vec<String> = kinds.into_iter().take(8).map(|k| k.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(24).collect()).collect();
    let line = if kinds.is_empty() { "health: ok".to_string() } else { format!("health: {} items ({})", kinds.len(), kinds.join(", ")) };
    // Every bar window runs its own health tile: one line per change for the whole app.
    static LAST: parking_lot::Mutex<String> = parking_lot::Mutex::new(String::new());
    let mut last = LAST.lock();
    if *last != line {
        crate::win32::exit_log(&line);
        *last = line;
    }
}

/// Diagnostic (build 209): the bar's own measurements of one tile (numbers and CSS keywords only), so an alignment
/// seen on the real screen can be read from the log without a screenshot. A handful of lines per run at most.
#[tauri::command]
pub fn layout_note(text: String) {
    static LEFT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(6);
    if LEFT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) <= 0 {
        return;
    }
    let text: String = text.chars().filter(|c| c.is_ascii_alphanumeric() || " .,:=-+%()/".contains(*c)).take(400).collect();
    crate::win32::exit_log(&format!("layout: {text}"));
}

/// Window layouts (build 135): `slot` is "desk" or "away". Returns how many windows were saved.
#[tauri::command]
pub async fn window_layout_save(app: AppHandle, slot: String) -> Result<usize, String> {
    crate::win32::win_layouts::save(&app.state::<AppState>().db, &slot)
}

/// Returns (windows moved, windows open).
#[tauri::command]
pub async fn window_layout_restore(app: AppHandle, slot: String) -> Result<(usize, usize), String> {
    crate::win32::win_layouts::restore(&app.state::<AppState>().db, &slot)
}

/// Monitor profiles (build 152): `slot` is "desk" or "away". Returns how many screens were remembered.
#[tauri::command]
pub async fn monitor_profile_save(app: AppHandle, slot: String) -> Result<usize, String> {
    blocking(move || crate::win32::monitor_controls::profile_save(&app.state::<AppState>().db, &slot)).await
}

/// Returns (screens set, screens saved).
#[tauri::command]
pub async fn monitor_profile_apply(app: AppHandle, slot: String, auto: bool) -> Result<(usize, usize), String> {
    blocking(move || crate::win32::monitor_controls::profile_apply(&app.state::<AppState>().db, &slot, auto)).await
}

#[tauri::command]
pub async fn disk_free() -> Result<serde_json::Value, String> {
    let (free, total) = telemetry::disk();
    Ok(serde_json::json!({ "freeGb": free, "totalGb": total }))
}

/// Every note on the desktop comes to the front.
#[tauri::command]
pub async fn sticky_show_all(app: AppHandle) -> Result<usize, String> {
    Ok(crate::stickies::show_all(&app))
}

#[tauri::command]
pub async fn sticky_set_on_top(app: AppHandle, id: String, on_top: bool) -> Result<Vec<crate::stickies::Sticky>, String> {
    crate::stickies::set_on_top(&app, &id, on_top)
}

#[tauri::command]
pub async fn sticky_restore(app: AppHandle) {
    crate::stickies::restore(&app);
}
