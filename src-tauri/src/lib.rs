mod app_icon;
mod commands;
mod diagnostics;
mod graphics;
mod history;
mod i18n;
mod lru;
mod providers;
mod storage;
mod updater;
mod url_actions;
mod self_update;
mod stickies;
mod meeting;
mod focus;
mod net_probe;
mod web_panel;
mod win32;

use parking_lot::RwLock;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};

use i18n::{Lang, Text, tr};
use storage::db::Db;
use storage::settings::Settings;
use win32::sentinel::{self, SentinelEvent};
use win32::taskbar;
use win32::window_manager;

pub use win32::guardian::GUARDIAN_FLAG;
pub use win32::win_key::WINKEY_FLAG;
pub use win32::dell::HELPER_FLAG as DELL_HELPER_FLAG;
pub fn run_dell_helper() {
    win32::dell::run_helper();
}

const TRAY_ID: &str = "lucent-tray";

/// Entry point of the out-of-process taskbar guardian (see win32/guardian.rs).
pub fn run_guardian(pid: u32) {
    win32::guardian::run(pid);
}

/// Entry point of the Windows key helper process (see win32/win_key.rs).
pub fn run_win_key_helper(args: &[String]) {
    win32::win_key::run_helper(args);
}

pub struct AppState {
    pub db: Db,
    pub settings: RwLock<Settings>,
}

/// Restore the native taskbar and exit the process.
pub fn restore_and_quit(app: &AppHandle, reason: &str) {
    win32::exit_log(&format!("quit: {reason}"));
    // Build 177's install (2026-12-18): this logged « quit » and then sat for 11 s until the installer's WM_CLOSE,
    // so one of the two steps below stalled before the watchdog was armed. A backstop arms it regardless, and the
    // step marks say which one it was next time.
    let _ = std::thread::Builder::new().name("herzbar-quit-backstop".into()).spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(5));
        win32::exit_log("quit: still running after 5 s, arming the exit watchdog anyway");
        win32::arm_exit_watchdog();
    });
    win32::win_key::set_enabled(app, None);
    win32::exit_log("quit: win key released");
    taskbar::restore_for_exit();
    win32::exit_log("quit: taskbar restored");
    win32::arm_exit_watchdog();
    app.exit(0);
}

/// Emergency hotkey: native taskbar back, persist "native" mode, dock re-centered on primary/bottom.
fn emergency_restore(app: &AppHandle) {
    taskbar::restore();
    let state = app.state::<AppState>();
    {
        let mut settings = state.settings.write();
        settings.taskbar_mode = "native".into();
        settings.position = "bottom".into();
        settings.monitor = None;
        settings.monitor_pinned = false;
        // `taskbar::restore` gave the whole work area back: keep it that way.
        settings.window_overlap = "float".into();
        let _ = settings.save(&state.db);
    }
    let settings = state.settings.read().clone();
    let lang = Lang::parse(&settings.language);
    let _ = app.emit("settings:changed", &settings);
    window_manager::relayout_and_broadcast(app);
    window_manager::push_toast(
        app,
        serde_json::json!({
            "id": "emergency-restore",
            "title": tr(lang, Text::ToastTaskbarRestored),
            "subtitle": tr(lang, Text::ToastTaskbarRestoredSub),
            "kind": "system",
        }),
    );
}

fn tray_menu(app: &AppHandle, lang: Lang) -> tauri::Result<Menu<tauri::Wry>> {
    let settings_item = MenuItem::with_id(app, "settings", tr(lang, Text::TraySettings), true, None::<&str>)?;
    let widgets_item = MenuItem::with_id(app, "picker", tr(lang, Text::TrayAddWidgets), true, None::<&str>)?;
    let restore_item = MenuItem::with_id(app, "restore", tr(lang, Text::TrayRestore), true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", tr(lang, Text::TrayRestoreQuit), true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    Menu::with_items(app, &[&widgets_item, &settings_item, &separator, &restore_item, &quit_item])
}

fn build_tray(app: &AppHandle, lang: Lang) -> tauri::Result<()> {
    let menu = tray_menu(app, lang)?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID).tooltip("Herzbar").menu(&menu);
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder
        .on_menu_event(|app, event| match event.id().as_ref() {
            // Menu events arrive on the main thread, where creating a window is safe.
            label @ ("settings" | "picker") => {
                if let Err(err) = window_manager::open_modal(app, label, None) {
                    eprintln!("[lucent] {err}");
                }
            }
            "restore" => emergency_restore(app),
            "quit" => restore_and_quit(app, "tray menu « Quitter »"),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

/// Re-label the tray menu after a language switch.
pub fn refresh_tray_language(app: &AppHandle, language: &str) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else { return };
    match tray_menu(app, Lang::parse(language)) {
        Ok(menu) => {
            let _ = tray.set_menu(Some(menu));
        }
        Err(err) => eprintln!("[lucent] could not rebuild the tray menu: {err}"),
    }
}

/// Gives `generate_handler!`'s closure its type, so the IPC counter can wrap it.
fn typed_handler<F: Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static>(f: F) -> F {
    f
}

pub fn run() {
    diagnostics::mark_start();
    // A `tauri dev` build loads its pages from the Vite server. Relaunched without it (Windows
    // restoring apps at sign-in), every overlay would show a full-size "can't reach this page".
    #[cfg(not(feature = "custom-protocol"))]
    {
        // Vite binds `localhost`, which Node resolves to ::1 on Windows: probe IPv4 and IPv6.
        let vite_up = [std::net::SocketAddr::from(([127, 0, 0, 1], 1420)), std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 1420))]
            .iter()
            .any(|addr| std::net::TcpStream::connect_timeout(addr, std::time::Duration::from_millis(500)).is_ok());
        if !vite_up {
            win32::exit_log("start refused: dev build without its Vite server");
            return;
        }
    }

    // Every start and every refusal is logged (2026-12-10: after a reboot Herzbar did not come up and left no trace, so
    // a launch that never happened could not be told from one that quit at once).
    let since_boot = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } / 1000;
    win32::exit_log(&format!("start {} ({} s after boot)", env!("CARGO_PKG_VERSION"), since_boot));
    // Invariant 4: refuse to start (and touch nothing) when another instance is running.
    let Some(instance_guard) = win32::acquire_single_instance() else {
        // Opened by a lucent:// link: the running Herzbar does it.
        if let Some(url) = url_actions::url_arg() {
            let sent = url_actions::forward(&url);
            win32::exit_log(&format!("link handed to the running Herzbar (delivered: {sent})"));
            return;
        }
        win32::exit_log("start refused: another Herzbar holds the single-instance mutex");
        return;
    };
    // Before anything below opens %APPDATA%\lucent (taskbar state, db) or creates the WebView2 profile.
    storage::db::migrate_legacy_data();

    win32::install_crash_guards();
    taskbar::init();
    win32::guardian::spawn();

    // lucent's async work is a handful of HTTPS polls and short blocking commands: two workers
    // are plenty, and far cheaper than Tokio's default of one thread (and stack) per logical core.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(8)
        .thread_name("lucent-async")
        .enable_all()
        .build()
        .expect("build the async runtime");
    tauri::async_runtime::set(runtime.handle().clone());

    let db = Db::open().expect(r"open %APPDATA%\lucent\lucent.db");
    let settings = Settings::load(&db);
    // The arranged group outlives a Herzbar update: its windows are still there.
    if let Some(group) = db.kv_get("arrange_group").and_then(|j| serde_json::from_str::<Vec<i64>>(&j).ok()) {
        win32::tile::set_group(group.into_iter().map(|h| h as isize).collect());
    }
    // Autostart follows the setting (on for a fresh install) and is re-pointed at this exe on every
    // start, so a moved or renamed copy (lucent.exe -> Herzbar.exe) keeps launching with Windows.
    // Builds run from cargo's `target\` (dev, e2e) never register implicitly; the Settings toggle still does.
    let build_output = std::env::current_exe().map(|p| p.components().any(|c| c.as_os_str().eq_ignore_ascii_case("target") || c.as_os_str().eq_ignore_ascii_case("debug"))).unwrap_or(true);
    if settings.launch_at_login && !build_output {
        // It runs schtasks: off the startup path.
        std::thread::spawn(|| {
            let _ = win32::set_launch_at_login(true);
        });
    }

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState { db, settings: RwLock::new(settings) })
        // Image-frame widget files (read-only, our own file names only).
        .register_asynchronous_uri_scheme_protocol("wgmedia", |ctx, request, responder| {
            // The web panel shows remote pages: none of Herzbar's own resources are served to it.
            if ctx.webview_label() == web_panel::LABEL {
                return responder.respond(web_panel::forbidden());
            }
            let path = request.uri().path().to_string();
            std::thread::spawn(move || responder.respond(storage::media::response(&path)));
        })
        .register_asynchronous_uri_scheme_protocol("glass", |ctx, request, responder| {
            // Desktop captures never reach the remote pages of the web panel.
            if ctx.webview_label() == web_panel::LABEL {
                return responder.respond(web_panel::forbidden());
            }
            let query = request.uri().query().unwrap_or("");
            let panel = query.split('&').any(|p| p == "panel=1");
            let dock = query.split('&').find_map(|p| p.strip_prefix("dock="));
            responder.respond(graphics::capture_response(panel, dock));
        })
        .invoke_handler({
            let handler = typed_handler(tauri::generate_handler![
            commands::get_settings,
            commands::set_bar_backdrop,
            commands::bar_backdrop_held,
            commands::update_settings,
            commands::get_dock_layout,
            commands::set_hit_regions,
            commands::overlay_ready,
            commands::snap_dock_to_cursor,
            commands::set_dock_position,
            commands::set_taskbar_mode,
            commands::restore_taskbar_and_quit,
            commands::open_window,
            commands::close_window,
            commands::push_toast,
            commands::toast_take_pending,
            commands::toast_idle,
            commands::set_telemetry_demand,
            commands::set_glass_rect,
            commands::get_glass_status,
            commands::user_display_name,
            commands::set_menu_backdrop,
            commands::list_apps,
            commands::pin_app,
            commands::unpin_app,
            commands::pin_paths,
            commands::pick_program,
            commands::shelf_drag,
            commands::get_app_icon,
            commands::activate_window,
            commands::genie_prepare,
            commands::preview_window_animation,
            commands::launch_app,
            commands::open_files_with,
            commands::set_dock_icon_rects,
            commands::open_target,
            commands::join_meeting,
            commands::search_installed_apps,
            commands::audio_state,
            commands::audio_set_volume,
            commands::audio_feedback,
            commands::audio_step,
            commands::audio_set_mute,
            commands::audio_set_device,
            commands::get_audio_sessions,
            commands::set_app_volume,
            commands::set_app_mute,
            commands::get_tray_icons,
            commands::tray_icon_action,
            commands::tray_icon_menu,
            commands::keep_awake_state,
            commands::battery_details,
            commands::power_mode,
            commands::update_pending,
            commands::set_power_mode,
            commands::dell_settings,
            commands::set_dell_setting,
            commands::dell_installed,
            commands::dell_helper,
            commands::set_dell_helper,
            commands::network_details,
            commands::keep_awake_set,
            commands::network_reach,
            commands::complete_path,
            commands::open_path,
            commands::get_brightness,
            commands::set_brightness,
            commands::account_status,
            commands::account_login,
            commands::media_state,
            commands::audio_viz_subscribe,
            commands::media_command,
            commands::media_pause,
            commands::media_open_source,
            commands::get_screen_time,
            commands::get_focus_day,
            commands::set_radio,
            commands::set_hotspot,
            commands::power_action,
            commands::open_winx_item,
            commands::toggle_notifications,
            commands::get_app_window_previews,
            commands::focus_app_window,
            commands::close_app_window,
            commands::set_win_key_search,
            commands::winkey_ack,
            commands::check_for_update,
            commands::keyboard_label,
            commands::set_keyboard_watch,
            commands::set_gpu_demand,
            commands::keyboard_layouts,
            commands::set_keyboard_layout,
            commands::get_providers,
            commands::refresh_provider,
            commands::set_secret,
            commands::get_secret_names,
            commands::focus_claude_session,
            commands::google_calendar_status,
            commands::google_dashboard_client,
            commands::import_google_client,
            commands::google_calendar_login,
            commands::google_calendar_logout,
            commands::google_calendars,
            commands::set_google_calendar_shown,
            commands::todoist_close,
            commands::todoist_views,
            commands::todoist_view,
            commands::todoist_quick_add,
            commands::get_presenting,
            commands::presenting_auto,
            commands::presenting_off,
            commands::meeting_state,
            commands::meeting_set,
            commands::claude_sessions,
            commands::claude_approval_decide,
            commands::set_presenting,
            commands::toggle_web_panel,
            commands::geocode_city,
            commands::metric_history,
            commands::wifi_connect_with_key,
            commands::search_mawaqit_mosques,
            commands::fetch_mawaqit_timings,
            commands::notify_native,
            commands::add_local_event,
            commands::delete_local_event,
            commands::get_layout,
            commands::save_layout,
            commands::get_note,
            commands::save_note,
            commands::list_todos,
            commands::add_todo,
            commands::set_todo_done,
            commands::delete_todo,
            commands::clear_done_todos,
            commands::clipboard_list,
            commands::clipboard_paste,
            commands::clipboard_pin,
            commands::clipboard_delete,
            commands::clipboard_clear,
            commands::media_seek,
            commands::system_details,
            commands::clear_ram,
            commands::mic_state,
            commands::mic_set_mute,
            commands::call_state,
            commands::zoom_toggle,
            commands::display_count,
            commands::drop_copy_paths,
            commands::copy_text,
            commands::drop_send_folder,
            commands::drop_taildrop,
            commands::syncfit_status,
            commands::syncfit_send,
            commands::syncfit_seen,
            commands::syncfit_conflict_show,
            commands::syncthing_overview,
            commands::syncthing_set_paused,
            commands::syncthing_rescan,
            commands::syncthing_set_auto_pause,
            commands::syncthing_add_folder,
            commands::syncthing_remove_folder,
            commands::syncthing_edit_folder,
            commands::syncthing_start,
            commands::syncthing_edits,
            commands::pick_folder,
            commands::top_processes,
            commands::recent_files,
            commands::open_recent,
            commands::sun_times,
            commands::usb_drives,
            commands::usb_eject,
            commands::media_frame_save,
            commands::media_frame_delete,
            commands::wifi_networks,
            commands::wifi_connect,
            commands::wifi_disconnect,
            commands::bluetooth_devices,
            commands::accessories_low,
            commands::bluetooth_pair,
            commands::bluetooth_audio_connect,
            commands::av_mixer_state,
            commands::av_set_balance,
            commands::av_set_input_device,
            commands::av_set_input_volume,
            commands::av_set_input_mute,
            commands::av_set_listen,
            commands::av_set_app_route,
            commands::av_set_ducking,
            commands::av_levels_subscribe,
            commands::displays_state,
            commands::display_set_mode,
            commands::display_set_orientation,
            commands::display_set_topology,
            commands::display_set_primary,
            commands::display_arrange,
            commands::display_align,
            commands::display_align_guides,
            commands::display_align_guides_hide,
            commands::display_layout_saved,
            commands::display_layout_restore,
            commands::display_set_hdr,
            commands::display_detach,
            commands::sticky_list,
            commands::sticky_save,
            commands::sticky_delete,
            commands::sticky_set_pinned,
            commands::sticky_trash,
            commands::sticky_untrash,
            commands::sticky_stack,
            commands::sticky_set_out,
            commands::sticky_show_all,
            commands::disk_free,
            commands::health_note,
            commands::layout_note,
            commands::window_layout_save,
            commands::window_layout_restore,
            commands::monitor_profile_save,
            commands::monitor_profile_apply,
            commands::sticky_set_on_top,
            commands::sticky_restore,
            commands::display_confirm,
            commands::display_revert,
            commands::web_state_get,
            commands::web_state_set,
            commands::web_state_ack,
            commands::settings_export,
            commands::settings_import,
            commands::updates_state,
            commands::updates_install,
            commands::updates_check,
            commands::updates_set_quiet,
            commands::monitor_details,
            commands::monitor_set_contrast,
            commands::monitor_set_input,
            commands::brightness_schedule_get,
            commands::brightness_schedule_set,
            commands::bluetooth_nearby,
            commands::virtual_desktops,
            commands::switch_desktop,
            commands::app_window_command,
            commands::set_live_thumbnails,
            commands::hung_apps,
            commands::end_hung_app,
            commands::end_app_task,
            commands::arrange_screens,
            commands::arrange_apply,
            commands::open_native_start,
            commands::arrange_group,
            commands::arrange_group_summon,
            commands::setup_layouts_list,
            commands::setup_layouts_set,
            commands::setup_layouts_tidy,
            commands::setup_layouts_undo_icons,
            commands::arrange_min_sizes,
            commands::bug_report_snapshot,
            commands::open_bug_report,
            commands::save_bug_report,
            commands::report_client_error,
            commands::report_action,
            commands::launch_app_admin,
            commands::uninstall_app,
            commands::app_recent_files,
            commands::browser_profiles,
            commands::launch_browser_profile,
            commands::shelf_list,
            commands::shelf_add,
            commands::shelf_remove,
            commands::shelf_open,
            commands::shelf_copy,
            commands::export_recipe,
            commands::search_hotkey_status,
            commands::mic_hotkey_status,
            commands::approve_hotkey_status,
            commands::launch_new_window,
        ]);
            // Counted only while `lucent://diag/threads` samples: which commands keep the async pool busy.
            move |invoke: tauri::ipc::Invoke| {
                win32::thread_cpu::count_ipc(invoke.message.command());
                handler(invoke)
            }
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                // Picker / settings are created on demand and simply close (their webview is
                // destroyed with them). Closing the dock or toast overlay (Alt+F4, `taskkill`)
                // quits, restoring the taskbar first.
                if window.label() == web_panel::LABEL {
                    // Alt+F4 on the web panel closes the panel, not Herzbar.
                    api.prevent_close();
                    let _ = window.hide();
                } else if window_manager::modal_spec(window.label(), Lang::Fr).is_none() {
                    api.prevent_close();
                    restore_and_quit(window.app_handle(), &format!("close requested on the {} window (Alt+F4 / WM_CLOSE / taskkill)", window.label()));
                }
            }
            // Settings refracts the desktop behind it: the capture follows the window.
            WindowEvent::Focused(true) => win32::notification_center::on_own_window(),
            WindowEvent::Destroyed if window.label() == "toast" => window_manager::on_toast_destroyed(window.app_handle()),
            WindowEvent::Destroyed => {
                if window_manager::modal_spec(window.label(), Lang::Fr).is_some() {
                    window_manager::on_modal_destroyed(window.label());
                }
            }
            _ => {}
        })
        .on_page_load(|webview, _| win32::camera_access::allow_on(webview))
        .setup(|app| {
            let handle = app.handle().clone();
            let settings = handle.state::<AppState>().settings.read().clone();

            // The taskbar mode is applied by the dock page's first `overlay_ready`, never before: a dock that never came up
            // (broken WebView2, GPU) left the PC with neither taskbar nor Start, again after every reboot (autostart).
            // A Herzbar killed before its guardian ran may have left its reserved bands behind.
            win32::appbar::repair_from_persisted();
            win32::sentinel::set_search_hotkey(settings.search_hotkey);
            win32::sentinel::set_mic_hotkey(&settings.mic_hotkey);
            win32::sentinel::set_approve_hotkey(&settings.approve_hotkey);

            window_manager::layout_windows(&handle);
            // The toast window is created by the first toast (`window_manager::push_toast`).
            if let Some(window) = handle.get_webview_window("dock") {
                // Shown by `overlay_ready` once the webview painted.
                window_manager::prepare_overlay(&window);
            }
            // Fallback: never leave the user without a dock if the frontend fails to report. The taskbar stays as it is then.
            let ready_handle = handle.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(30));
                if !window_manager::dock_reported() {
                    win32::exit_log("the dock page did not come up within 30 s: the taskbar is left as it is");
                }
                let h = ready_handle.clone();
                let _ = ready_handle.run_on_main_thread(move || window_manager::mark_overlay_ready(&h, "dock"));
            });

            win32::presence::start(handle.clone());
            let sentinel_handle = handle.clone();
            sentinel::start(Box::new(move |event| match event {
                SentinelEvent::EmergencyRestore => {
                    diagnostics::action("hotkey", "Ctrl+Alt+Shift+R: taskbar restored");
                    emergency_restore(&sentinel_handle)
                }
                SentinelEvent::SessionEnding => {
                    win32::exit_log("session ending (logoff / shutdown)");
                    taskbar::restore();
                }
                SentinelEvent::CloseRequested => restore_and_quit(&sentinel_handle, "WM_CLOSE on the sentinel (graceful taskkill)"),
                SentinelEvent::TaskbarRecreated => {
                    diagnostics::action("system", "Explorer restarted (taskbar recreated)");
                    taskbar::reapply();
                    win32::appbar::explorer_restarted();
                }
                SentinelEvent::PresentingHotkey => {
                    diagnostics::action("hotkey", "presenting mode");
                    commands::toggle_presenting(&sentinel_handle);
                }
                SentinelEvent::BugReportHotkey => {
                    let h = sentinel_handle.clone();
                    std::thread::spawn(move || diagnostics::open_report(&h, "hotkey"));
                }
                SentinelEvent::ApproveHotkey => {
                    diagnostics::action("hotkey", "approve the shown Claude request");
                    providers::claude_local::approve_shown(&sentinel_handle);
                }
                SentinelEvent::SessionHotkey => {
                    diagnostics::action("hotkey", "next Claude session");
                    // One dock decides (each dock's page would otherwise jump once): the main dock.
                    let _ = sentinel_handle.emit_to("dock", "sessions:jump", ());
                }
                SentinelEvent::TaskHotkey => {
                    diagnostics::action("hotkey", "quick add task");
                    // The capsule's input needs the keyboard: the hotkey press lets this process take the foreground.
                    if let Some(dock) = sentinel_handle.get_webview_window("dock") {
                        let _ = dock.set_focus();
                    }
                    let _ = sentinel_handle.emit_to("dock", "now:quick-add", ());
                }
                SentinelEvent::NoteHotkey => {
                    diagnostics::action("hotkey", "new sticky note");
                    if let Err(e) = stickies::new_on_desktop(&sentinel_handle) {
                        win32::exit_log(&format!("new note hotkey failed: {e}"));
                    }
                }
                SentinelEvent::MicHotkey => {
                    url_actions::run(&sentinel_handle, url_actions::Action::Mic(url_actions::Mic::Toggle));
                }
                SentinelEvent::SearchHotkey => {
                    diagnostics::action("hotkey", "search hotkey");
                    let h = sentinel_handle.clone();
                    std::thread::spawn(move || window_manager::summon_search(&h));
                }
                SentinelEvent::WindowsChanged => {
                    let _ = window_manager::emit_to_docks(&sentinel_handle, "apps:windows", ());
                }
                SentinelEvent::KeyboardChanged => {
                    let _ = window_manager::emit_to_docks(&sentinel_handle, "keyboard:layout", crate::win32::sentinel::keyboard_label());
                }
                SentinelEvent::DevicesChanged => {
                    let _ = window_manager::emit_to_docks(&sentinel_handle, "usb:changed", ());
                }
                SentinelEvent::BrightnessChanged(percent) => {
                    let _ = sentinel_handle.emit("brightness:changed", percent);
                }
                SentinelEvent::Flash(hwnd) => {
                    let _ = window_manager::emit_to_docks(&sentinel_handle, "apps:flash", hwnd as i64);
                }
                SentinelEvent::ForegroundChanged(hwnd) => {
                    // Alt+Tab / Win key out of a fullscreen game: re-evaluate the dock right now.
                    window_manager::notify_foreground_changed();
                    let _ = window_manager::emit_to_docks(&sentinel_handle, "apps:foreground", hwnd as i64);
                    // Every switch: whether a Claude window is in front now, and which session it shows (the green
                    // "session finished" glow clears on it).
                    let claude = win32::apps_enum::claude_window_session(windows::Win32::Foundation::HWND(hwnd as *mut core::ffi::c_void));
                    let _ = window_manager::emit_to_docks(
                        &sentinel_handle,
                        "claude:foreground",
                        serde_json::json!({ "claude": claude.is_some(), "session": claude.flatten() }),
                    );
                }
            }));

            win32::genie::set_style(&settings.window_animation_style, &settings.window_animation_speed);
            win32::genie::set_title_bar_hook(settings.macos_window_animation);
            win32::os::set_eco_setting(settings.eco_mode);
            window_manager::start_hit_testing();
            // Files dragged onto the bar: drop targets on the docks' webview windows once they exist.
            win32::bar_drop::arm_after_startup(handle.clone());
            // Win+digit runs without the dock asking (its lone-Win menu may be off): once the dock exists.
            {
                let app = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    win32::win_key::apply(&app);
                });
            }
            window_manager::start_fullscreen_watch(handle.clone());
            graphics::start(handle.clone());
            graphics::configure(&handle, settings.uses_glass_capture(), settings.capture_visible, settings.glass_all_monitors);
            win32::memory::start();
            win32::media_smtc::start(handle.clone());
            win32::audio::start(handle.clone());
            win32::mic_watch::start();
            win32::camera_watch::start();
            win32::bluetooth::start_low_watch(handle.clone());
            if let Some(pins) = handle.state::<AppState>().db.kv_get("pinned_apps").and_then(|j| serde_json::from_str(&j).ok()) {
                win32::apps_enum::set_pins(pins);
            }
            let snapshot = handle
                .state::<AppState>()
                .db
                .kv_get("app_index")
                .and_then(|json| serde_json::from_str(&json).ok())
                .unwrap_or_default();
            let index_handle = handle.clone();
            win32::app_search::start(snapshot, move |hits| {
                if let Ok(json) = serde_json::to_string(hits) {
                    let _ = index_handle.state::<AppState>().db.kv_set("app_index", &json);
                }
                let _ = index_handle.emit("apps-index-updated", hits.len());
            });
            win32::screen_time::start(handle.clone());
            win32::calls::start(handle.clone());
            win32::syncfit::start(handle.clone());
            win32::syncthing::start(handle.clone());
            win32::dwm_guard::start();
            win32::setup_layouts::start(app.handle().clone());
            url_actions::register_scheme();
            url_actions::serve(handle.clone());
            self_update::start(handle.clone());
            win32::monitor_controls::start(handle.clone());
            if let Some(url) = url_actions::url_arg() {
                // Started by a link: let the windows come up first.
                let h = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(4));
                    url_actions::open(&h, &url);
                });
            }
            providers::claude_local::start(handle.clone());
            history::load(&handle.state::<AppState>().db);
            win32::telemetry::start(handle.clone());
            // History is recorded whether or not a tile shows telemetry (at the slow, history-only rate).
            win32::telemetry::set_demand("history", true);
            providers::api_poller::start(handle.clone());
            build_tray(&handle, Lang::parse(&settings.language))?;
            app_icon::apply(&handle);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("build lucent");

    app.run(|_app, event| {
        if let RunEvent::ExitRequested { .. } | RunEvent::Exit = event {
            if matches!(event, RunEvent::Exit) {
                win32::exit_log("run loop exit");
                history::save(&_app.state::<AppState>().db);
                // Global hooks go before the process: each is removed on the thread that set it.
                win32::genie::set_title_bar_hook(false);
                win32::win_key::set_enabled(_app, None);
                win32::window_previews::clear_live();
                sentinel::stop();
            }
            taskbar::restore_for_exit();
            win32::arm_exit_watchdog();
        }
    });

    taskbar::restore();
    runtime.shutdown_background();
    drop(instance_guard);
}
