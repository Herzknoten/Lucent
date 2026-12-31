//! Application settings, stored as one JSON document under kv key `settings`.
//! Every field has a default so older/partial documents always deserialize.

use serde::{Deserialize, Serialize};

use super::db::Db;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PreMeetingRule {
    pub enabled: bool,
    pub minutes: u32,
}
impl Default for PreMeetingRule {
    fn default() -> Self {
        Self { enabled: true, minutes: 2 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AiLimitRule {
    pub enabled: bool,
    pub threshold_percent: f64,
    /// Second, louder warning (once per reset window as well).
    pub critical_percent: f64,
    pub horizon_hours: f64,
}
impl Default for AiLimitRule {
    fn default() -> Self {
        Self { enabled: true, threshold_percent: 85.0, critical_percent: 95.0, horizon_hours: 24.0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RevenueRule {
    pub enabled: bool,
    pub milestones: Vec<f64>,
}
impl Default for RevenueRule {
    fn default() -> Self {
        Self { enabled: true, milestones: vec![1000.0, 3000.0, 5000.0, 10000.0] }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RenewalRule {
    pub enabled: bool,
    pub hours: f64,
    pub keywords: Vec<String>,
}
impl Default for RenewalRule {
    fn default() -> Self {
        Self {
            enabled: true,
            hours: 24.0,
            keywords: ["renewal", "subscription", "billing", "renews"].iter().map(|s| s.to_string()).collect(),
        }
    }
}

/// Alerts for problems that last (`win32::system_alerts`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SystemAlertRule {
    pub enabled: bool,
    pub cpu_temp_c: f64,
    pub memory_percent: f64,
    /// How long the processor or the memory must stay over its limit.
    pub minutes: f64,
    pub disk_free_gb: f64,
}
impl Default for SystemAlertRule {
    fn default() -> Self {
        Self { enabled: true, cpu_temp_c: 90.0, memory_percent: 90.0, minutes: 2.0, disk_free_gb: 15.0 }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Automations {
    pub pre_meeting_pause: PreMeetingRule,
    pub ai_limit_warning: AiLimitRule,
    pub revenue_milestone: RevenueRule,
    pub renewal_reminder: RenewalRule,
    pub system_alerts: SystemAlertRule,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WorldClock {
    pub label: String,
    pub time_zone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProviderConfig {
    pub leetcode_username: String,
    pub github_username: String,
    pub x_username: String,
    pub youtube_channel_id: String,
    pub instagram_user_id: String,
    pub tiktok_username: String,
    pub gmail_address: String,
    pub api_counter_url: String,
    pub api_counter_json_path: String,
    pub api_counter_label: String,
    pub weather_latitude: f64,
    pub weather_longitude: f64,
    pub weather_city: String,
    pub weather_fahrenheit: bool,
    /// Follow the approximate location of the internet connection (IP lookup, weather only) instead of `weather_city`,
    /// which stays the fallback.
    pub weather_auto_location: bool,
    pub revenue_goal: f64,
    pub deepseek_budget: f64,
    pub grok_budget: f64,
    /// Read Gemini CLI / Codex CLI credentials from the user's profile when no token is set.
    pub use_local_cli_credentials: bool,
    pub poll_minutes: u32,
    /// Todoist filter query for the Tasks widget.
    pub todoist_filter: String,
    /// ntfy server for the Alerts widget (topics and token are secrets).
    pub ntfy_server: String,
    /// « Stack feeds »: JSON endpoints in the Stack feed format (headers are a secret).
    pub stack_feeds: Vec<crate::providers::stack::StackFeed>,
    /// Claude sessions widget: the status endpoint (an https URL, e.g. one published with `tailscale serve`).
    pub claude_sessions_url: String,
    /// Drop verbs « Send to folder »: a local or network folder files dropped on the bar are copied into.
    pub drop_folder: String,
    /// A label for that folder on the verb ("rec-dev", "NAS"); empty shows the folder's own name.
    pub drop_folder_label: String,
    /// Drop verbs « Send to phone »: the Tailscale device name Taildrop sends to.
    pub taildrop_device: String,
}
impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            leetcode_username: String::new(),
            github_username: String::new(),
            x_username: String::new(),
            youtube_channel_id: String::new(),
            instagram_user_id: String::new(),
            tiktok_username: String::new(),
            gmail_address: String::new(),
            api_counter_url: String::new(),
            api_counter_json_path: String::new(),
            api_counter_label: "API calls".into(),
            weather_latitude: 40.7128,
            weather_longitude: -74.0060,
            weather_city: "New York".into(),
            weather_fahrenheit: true,
            weather_auto_location: true,
            revenue_goal: 15000.0,
            deepseek_budget: 50.0,
            grok_budget: 50.0,
            use_local_cli_credentials: false,
            poll_minutes: 5,
            todoist_filter: "Now".into(),
            ntfy_server: "https://ntfy.sh".into(),
            stack_feeds: Vec::new(),
            claude_sessions_url: String::new(),
            drop_folder: String::new(),
            drop_folder_label: String::new(),
            taildrop_device: String::new(),
        }
    }
}

/// « Heures de prière »: where the timetable comes from and which prayers ring.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PrayerConfig {
    /// "mawaqit" (a mosque's own timetable) | "city" (Aladhan astronomical calculation).
    pub source: String,
    pub mosque_slug: String,
    pub mosque_name: String,
    pub city: String,
    pub latitude: f64,
    pub longitude: f64,
    /// Aladhan method id: 3 MWL (default), 12 UOIF France, 2 ISNA, 4 Umm al-Qura, 17 JAKIM Malaysia.
    pub method: u32,
    /// Reminder before the adhan: 0 (off), 5, 10 or 15 minutes.
    pub reminder_minutes: u32,
    /// Prayers that notify: fajr, sunrise, dhuhr, asr, maghrib, isha.
    pub alerts: Vec<String>,
    pub chime: bool,
    pub native_toasts: bool,
}
impl Default for PrayerConfig {
    fn default() -> Self {
        Self {
            source: "city".into(),
            mosque_slug: String::new(),
            mosque_name: String::new(),
            city: String::new(),
            latitude: 0.0,
            longitude: 0.0,
            method: 3,
            reminder_minutes: 10,
            alerts: ["fajr", "dhuhr", "asr", "maghrib", "isha"].map(String::from).to_vec(),
            chime: true,
            native_toasts: true,
        }
    }
}

/// Default « Clair ↔ Givré » level: clear enough for the desktop to read through the glass.
pub const DEFAULT_FROST_LEVEL: f64 = 0.2;
/// The dock's distance from its screen edge until the user moves it (`window_manager::EDGE_MARGIN`).
pub const DEFAULT_DOCK_OFFSET: f64 = 10.0;
pub const MAX_DOCK_OFFSET: f64 = 48.0;

/// Largest « CSS personnalisé » kept (bytes).
pub const MAX_CUSTOM_CSS: usize = 32 * 1024;

/// Current settings document revision.
pub const SCHEMA: u32 = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub theme: String,
    pub size: String,
    pub position: String,
    pub monitor: Option<String>,
    /// The screen was picked in Settings › Dock: the dock stays there instead of following the cursor to another
    /// screen's edge (auto-hide then reacts on that screen only). Off: it follows, as before.
    pub monitor_pinned: bool,
    pub taskbar_mode: String,
    pub hide_on_fullscreen: bool,
    /// « Seulement sur le bureau »: the dock shows only while the desktop (or Herzbar itself) is in front, hidden over
    /// every app window (Discord user request: « I want it showing with the wallpaper, not all times »). Off by default.
    pub desktop_only: bool,
    /// While a fullscreen app has the dock hidden, a cursor resting still at the docked edge (no
    /// button held) for 650 ms peeks the dock. Off by default: aim flicks must never reveal it.
    pub fullscreen_dwell_reveal: bool,
    /// « Masquer automatiquement le dock »: slide away when the cursor leaves, reveal at the screen edge. On for new installs.
    pub auto_hide_dock: bool,
    /// « Dock sur tous les écrans »: an extra dock on every other monitor. On by default.
    pub dock_all_monitors: bool,
    /// « Verre liquide sur tous les écrans »: extra docks get their own live capture (one more desktop
    /// duplication and thread per extra screen, so more CPU / RAM). Off by default: they paint the theme surface.
    pub glass_all_monitors: bool,
    /// macOS genie on dock minimize / restore; off = Windows' own window animation.
    pub macos_window_animation: bool,
    /// An amber ring around the window a session jump brings up, until he types, clicks or scrolls in it
    /// (win32/highlight.rs). Richard, 2026-12-10.
    pub highlight_after_jump: bool,
    /// Toasts when « Sync my edits » sends a document's edits through Syncthing and when they are synced
    /// (win32/syncthing.rs).
    pub sync_pause_toasts: bool,
    /// The live spectrum of what is playing in the music tile, its flyout and the floating player
    /// (win32/audio_viz.rs). Richard, 2026-12-12; on by default.
    pub music_visualizer: bool,
    /// Minutes the music tile stays once nothing plays, unless a music app is open (build 250, Richard); 0 = always.
    pub music_hide_minutes: u32,
    /// Live DWM thumbnails in the hover previews (off: the still PNG only). A kill switch for bisecting dwm.exe
    /// crashes in udwm.dll on Richard's laptop (2026-12-10); on by default.
    pub live_thumbnails: bool,
    /// The « Windows 11 dark » theme's DWM acrylic behind the bar (off: the theme's flat surface). Same bisect switch.
    pub acrylic_backdrop: bool,
    /// Motion used while `macos_window_animation` is on: "genie" | "pop" | "glide" | "windows" | "none" (old "warp" = genie).
    pub window_animation_style: String,
    /// Genie length preset: "fast" (190 ms) | "normal" (260 ms) | "smooth" (340 ms).
    pub window_animation_speed: String,
    /// How the bar moves (build 242): "springy" | "calm" (no overshoot, no hopping icons). Windows' own « Animation
    /// effects » switch wins over both.
    pub bar_motion: String,
    /// "relaxed" | "normal" | "snappy".
    pub bar_motion_speed: String,
    /// Dock glass tint swatch: "clear" | "azure" | "violet" | "mint" | "smoke" | "rose" | "amber" | "ocean".
    pub glass_tint: String,
    /// The first-launch Setup Wizard was finished (false only for a fresh install).
    pub has_completed_setup: bool,
    pub simulation: bool,
    pub do_not_disturb: bool,
    pub launch_at_login: bool,
    /// « Mode économie (PC peu puissant) »: live glass at 15 fps, slower hardware sampling. A missing
    /// value (fresh install or an older settings document) starts on when the PC is low-end.
    pub eco_mode: bool,
    pub accent: String,
    /// UI language: "fr" (default) | "en" | "es" | "de" | "pt" | "it" | "ru" | "tr" | "ar" | "ja" | "ko" | "zh" | "nl" | "fa".
    pub language: String,
    /// « Clair ↔ Givré »: 0.0 ultra-clear optical glass .. 1.0 deep matte frost (0.2 default).
    pub glass_frost_level: f64,
    /// « Mode Clear »: no bar background, every widget floats in its own capsule.
    pub clear_mode: bool,
    /// « Ambiance Musique »: soft glow tinted by the playing track's cover art.
    pub music_ambiance: bool,
    /// « Effet de bulle »: the capsule swells under the cursor (shader droplet + icon room).
    pub glass_bulge: bool,
    /// « Visible dans les captures »: liquid glass refracts a still snapshot of the desktop so the dock
    /// can drop WDA_EXCLUDEFROMCAPTURE and show up in screenshots / streams.
    pub capture_visible: bool,
    /// Module Manager: widget modules switched off (their tiles leave the dock and the picker, layout kept).
    pub disabled_modules: Vec<String>,
    /// "all" = every app window on the dock; "monitor" = only windows on the dock's monitor.
    pub apps_scope: String,
    /// Dock app icons in this order (app ids); apps not listed follow in their usual order.
    pub app_order: Vec<String>,
    /// How many app icons the dock shows (0 = all).
    pub apps_max: u32,
    /// Percent per wheel notch over a dock app icon (that app's mixer volume): 1, 2 or 5.
    pub app_volume_step: u32,
    /// A lone Windows key press opens Herzbar search instead of Start (off by default).
    pub win_key_search: bool,
    /// A lone Windows key press opens Herzbar's Start menu instead of Windows' (on by default, Windows Start stays one more press away; wins over search).
    pub win_key_menu: bool,
    /// The bar's Start button and a lone Windows key press open Windows' own Start menu, not Herzbar's (on by
    /// default since build 185; wins over `win_key_menu`).
    pub native_start: bool,
    /// Win+1 … Win+0 open the bar's apps, whether or not the lone Windows key opens Herzbar's menu (on by default).
    pub win_key_digits: bool,
    /// Alt+Space opens Herzbar search (off by default: it is Windows' window menu and PowerToys Run's shortcut).
    pub search_hotkey: bool,
    /// Build 162: the microphone mute shortcut, e.g. « Ctrl+Alt+F9 ». Empty: Win+Alt+M.
    pub mic_hotkey: String,
    /// Build 165: the shortcut that approves the Claude request whose notice is showing. Empty: Win+Alt+Y.
    pub approve_hotkey: String,
    /// "float": windows go under the dock (full-height work area); "reserve": the dock's band is taken off the
    /// work area so maximized windows stop above it (only while the dock does not auto-hide).
    pub window_overlap: String,
    /// Distance between the dock and its screen edge, logical px (0 .. 48).
    pub dock_offset: f64,
    /// « Style de la barre : Pleine largeur »: a top / bottom dock spans its whole screen edge, flush with it (no offset),
    /// square corners, like the Windows taskbar. Side docks ignore it.
    pub full_width: bool,
    /// Bar style « Islands » (build 243, Richard: « add it as a theme or style »): separate capsules around a centre
    /// pill, laid out and reserving space like the full-width bar but off the edge by `dock_offset`. Wins over
    /// `full_width`, which keeps its value for the way back. Side docks ignore it.
    pub bar_islands: bool,
    /// « Contour » (every theme): the bar border, its inner lip, the tile rings and the glass rim. Off = no line at all.
    pub bar_outline: bool,
    /// Full bar: the day as a hairline along its inner edge, calendar events as segments, a tick for now
    /// (Richard, 2026-12-09: on by default, switchable from the bar's menu).
    pub bar_timeline: bool,
    /// Event kinds left off the timeline (`TimelineKind` in src/lib/timeline.ts), build 251.
    pub timeline_hide: Vec<String>,
    /// An evening with nothing left shows tomorrow on the timeline too.
    pub timeline_tomorrow: bool,
    /// Full bar: one quiet coloured glow along the inner edge for the most urgent signal (meeting soon, a failed check,
    /// a focus session).
    pub edge_glow: bool,
    /// The bell at the end of the bar: Windows' notification panel (build 244, Richard: no way to it from the bar).
    pub bar_notifications: bool,
    /// Full bar: widgets on automatic size use spare room to show more (build 238, on by default).
    pub grow_widgets: bool,
    /// Contexts (Richard, 2026-12-09): tiles marked « at the desk » or « away » show only there. "auto" reads it from
    /// the screens (two or more connected = at the desk); "desk" / "away" pin it.
    pub bar_context: String,
    /// Meeting mode: presenting mode switches itself on while a call holds the microphone, and off after.
    pub private_in_calls: bool,
    /// Build 121 « quiet bar » (Richard: the bar lacked the Windows taskbar's professional feel): one text size, icons
    /// in one colour at rest, colour only for what needs him.
    pub quiet_bar: bool,
    /// Build 133, call devices: the microphone and the output a call switches to (endpoint ids; empty = leave as is).
    /// The previous ones come back when the call ends.
    pub call_input: String,
    pub call_output: String,
    /// Clock format: "auto" (the language decides) | "12h" | "24h" (any language).
    pub time_format: String,
    /// The dock's Start button picture: a `storage::media` file name (GIF / PNG / JPG / WebP in `widget_media`),
    /// `None` = the default mark.
    pub start_button_image_path: Option<String>,
    /// Start button width in square tiles (1 .. 4), set by dragging its edge.
    pub start_button_width: f64,
    /// Settings › Avancé « CSS personnalisé »: the user's own stylesheet, applied to the docks only (#15).
    /// Capped at `MAX_CUSTOM_CSS` bytes.
    pub custom_css: String,
    /// « Web panels »: the user's own web apps, opened from the dock in a pop-out window.
    pub web_panels: Vec<crate::providers::stack::StackFeed>,
    /// Tray apps shown on the bar beside the ^ chevron (dragged out of its card), in order: the exe's
    /// `app_search::stable_key` (a TrayIcon's `key`), or `name:<name>` for an icon without one.
    pub tray_pinned: Vec<String>,
    /// How the picture fills the Start button: "cover" | "contain".
    pub start_button_fit: String,
    /// Dock corner radius in px (cards follow concentrically).
    pub dock_radius: f64,
    /// Liquid-glass refraction strength multiplier (0.5 .. 2, 1 = calibrated default).
    pub glass_refraction: f64,
    /// Settings document revision, see `Settings::parse`.
    pub schema: u32,
    pub pomodoro_focus_minutes: u32,
    pub pomodoro_break_minutes: u32,
    pub world_clocks: Vec<WorldClock>,
    pub automations: Automations,
    pub providers: ProviderConfig,
    pub prayer: PrayerConfig,
}

impl Default for WorldClock {
    fn default() -> Self {
        Self { label: "NYC".into(), time_zone: "America/New_York".into() }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "beige".into(), // the Lucent icon colour; a new install starts in Lucent, not the WinGlass glass
            size: "medium".into(),
            position: "bottom".into(),
            monitor: None,
            monitor_pinned: false,
            taskbar_mode: "completely_hidden".into(),
            hide_on_fullscreen: true,
            desktop_only: false,
            fullscreen_dwell_reveal: false,
            auto_hide_dock: true,
            dock_all_monitors: true,
            glass_all_monitors: false,
            macos_window_animation: true,
            live_thumbnails: true,
            highlight_after_jump: true,
            sync_pause_toasts: true,
            music_visualizer: true,
            music_hide_minutes: 5,
            acrylic_backdrop: true,
            window_animation_style: "genie".into(),
            window_animation_speed: "normal".into(),
            bar_motion: "springy".into(),
            bar_motion_speed: "normal".into(),
            glass_tint: "clear".into(),
            has_completed_setup: false,
            simulation: false,
            do_not_disturb: false,
            // « Lancer au démarrage de Windows » is on for a fresh install.
            launch_at_login: true,
            eco_mode: crate::win32::os::low_end_pc(),
            accent: "#0A84FF".into(),
            language: "fr".into(),
            glass_frost_level: DEFAULT_FROST_LEVEL,
            clear_mode: false,
            music_ambiance: false,
            glass_bulge: true,
            capture_visible: false,
            disabled_modules: Vec::new(),
            apps_scope: "all".into(),
            app_order: Vec::new(),
            apps_max: 0,
            app_volume_step: 5,
            win_key_search: false,
            win_key_menu: true, // on by default (also for WinGlass users, whose settings never had the key)
            native_start: true,
            win_key_digits: true,
            search_hotkey: false,
            mic_hotkey: String::new(),
            approve_hotkey: String::new(),
            window_overlap: "float".into(),
            dock_offset: DEFAULT_DOCK_OFFSET,
            full_width: false,
            bar_islands: false,
            bar_outline: true,
            bar_timeline: true,
            timeline_hide: vec!["allDay".into()],
            timeline_tomorrow: true,
            edge_glow: true,
            bar_notifications: true,
            grow_widgets: true,
            bar_context: "auto".into(),
            private_in_calls: true,
            quiet_bar: true,
            call_input: String::new(),
            call_output: String::new(),
            time_format: "auto".into(),
            start_button_image_path: None,
            start_button_width: 1.0,
            custom_css: String::new(),
            web_panels: Vec::new(),
            tray_pinned: Vec::new(),
            start_button_fit: "cover".into(),
            dock_radius: 22.0,
            glass_refraction: 1.0,
            schema: SCHEMA,
            pomodoro_focus_minutes: 25,
            pomodoro_break_minutes: 5,
            world_clocks: vec![
                WorldClock { label: "NYC".into(), time_zone: "America/New_York".into() },
                WorldClock { label: "LDN".into(), time_zone: "Europe/London".into() },
                WorldClock { label: "TYO".into(), time_zone: "Asia/Tokyo".into() },
            ],
            automations: Automations::default(),
            providers: ProviderConfig::default(),
            prayer: PrayerConfig::default(),
        }
    }
}

impl Settings {
    pub fn load(db: &Db) -> Settings {
        // First run: the interface follows the Windows display language (upstream defaulted to French).
        let Some(json) = db.kv_get("settings") else { return Settings { language: crate::i18n::windows_ui_language().into(), ..Settings::default() } };
        let (settings, migrated) = Settings::parse(&json);
        if migrated {
            let _ = settings.save(db);
        }
        settings
    }

    /// At most 32 pinned tray apps, each key at most 600 bytes, no duplicates.
    pub fn cap_tray_pinned(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.tray_pinned.retain(|k| !k.is_empty() && k.len() <= 600 && seen.insert(k.clone()));
        self.tray_pinned.truncate(32);
    }

    /// Parse a stored document, upgrading older revisions. Returns `(settings, changed)`.
    /// Cut an oversized custom stylesheet at a character boundary.
    pub fn cap_custom_css(&mut self) {
        if self.custom_css.len() > MAX_CUSTOM_CSS {
            let mut end = MAX_CUSTOM_CSS;
            while !self.custom_css.is_char_boundary(end) {
                end -= 1;
            }
            self.custom_css.truncate(end);
        }
    }

    pub fn parse(json: &str) -> (Settings, bool) {
        let Ok(mut settings) = serde_json::from_str::<Settings>(json) else { return (Settings::default(), false) };
        // `#[serde(default)]` fills a missing `schema` with the current one, so read it raw.
        let raw = serde_json::from_str::<serde_json::Value>(json).ok();
        let stored = raw.as_ref().and_then(|v| v.get("schema").and_then(|s| s.as_u64())).unwrap_or(1) as u32;
        let migrated = stored < SCHEMA;
        // The old « Bannière large » flag became a free width; it showed at about 2.5 tiles.
        if raw.as_ref().is_some_and(|v| v.get("startButtonWide") == Some(&serde_json::Value::Bool(true)) && v.get("startButtonWidth").is_none()) {
            settings.start_button_width = 2.5;
        }
        settings.start_button_width = if settings.start_button_width.is_finite() { settings.start_button_width.clamp(1.0, 4.0) } else { 1.0 };
        if stored < 2 && settings.taskbar_mode == "auto_hide" {
            // Revision 2: an auto-hidden Windows 11 taskbar still pops up over the dock when the
            // cursor touches the screen edge, so the old default becomes "completely hidden".
            // "native" (explicit choice, or set by the emergency hotkey) is left alone.
            settings.taskbar_mode = "completely_hidden".into();
        }
        if stored < 3 && settings.automations.pre_meeting_pause.minutes == 5 {
            // Revision 3: media pauses 2 minutes before a meeting (the old default was 5). A value
            // the user picked themselves is kept.
            settings.automations.pre_meeting_pause.minutes = 2;
        }
        if stored < 4 {
            // Revision 4: the 3-stop frost picker became the continuous « Clair ↔ Givré » slider, and
            // the CSS-only "ios-glass" theme gave way to the shader's Matte Liquid Glass.
            let frost = raw.as_ref().and_then(|v| v.get("glassFrost").and_then(|f| f.as_str()));
            settings.glass_frost_level = match frost {
                Some("subtle") => 0.25,
                Some("deep") => 0.9,
                _ => 0.5,
            };
            if settings.theme == "ios-glass" {
                settings.theme = "matte-glass".into();
            }
        }
        if stored < 5 && settings.glass_frost_level == 0.5 {
            // Revision 5: the default glass got clearer (0.5 -> 0.32). A level the user picked is kept.
            settings.glass_frost_level = 0.32;
        }
        if stored < 6 && settings.glass_frost_level == 0.32 {
            // Revision 6: crystal-clear default (0.32 -> 0.2). A level the user picked is kept.
            settings.glass_frost_level = DEFAULT_FROST_LEVEL;
        }
        if stored < 7 {
            // Revision 7: the first-launch Setup Wizard. An existing install has been set up already.
            settings.has_completed_setup = true;
        }
        if stored < 8 {
            // Revision 8: the Windows taskbar is hidden for everyone once (Herzbar 2.0.2), whatever was picked before.
            // A choice made after that, the emergency hotkey included, is kept.
            settings.taskbar_mode = "completely_hidden".into();
        }
        if stored < 10 {
            // Revision 10 (2026-12-19): the window animation goes back to Windows' own, once. dwm.exe faulted in udwm.dll
            // on the XPS within a second of a genie thumbnail being registered (dwm-trace.log, 20:44:27.559Z), the same
            // fault as on the Dell. The switch in Settings turns it back on, and that choice is then kept.
            settings.macos_window_animation = false;
        }
        settings.glass_frost_level = if settings.glass_frost_level.is_finite() { settings.glass_frost_level.clamp(0.0, 1.0) } else { DEFAULT_FROST_LEVEL };
        settings.dock_radius = if settings.dock_radius.is_finite() { settings.dock_radius.clamp(8.0, 34.0) } else { 22.0 };
        settings.glass_refraction = if settings.glass_refraction.is_finite() { settings.glass_refraction.clamp(0.5, 2.0) } else { 1.0 };
        settings.cap_custom_css();
        settings.dock_offset = if settings.dock_offset.is_finite() { settings.dock_offset.clamp(0.0, MAX_DOCK_OFFSET) } else { DEFAULT_DOCK_OFFSET };
        if !matches!(settings.time_format.as_str(), "12h" | "24h") {
            settings.time_format = "auto".into();
        }
        if settings.window_overlap != "reserve" {
            settings.window_overlap = "float".into();
        }
        // Only a file this app stored itself (never a path) is shown as the Start button.
        settings.start_button_image_path.take_if(|name| !crate::storage::media::valid_name(name));
        if settings.start_button_fit != "contain" {
            settings.start_button_fit = "cover".into();
        }
        // Revision 9 (2026-12-19): app ids leave a Store app's version (and a taskbar pin's user folder) out, so the dock
        // order and the bar's tray pins survive app updates and machine moves. Idempotent: a stored list from an older
        // copy (an imported bundle) is rewritten too, and two versions of one app collapse onto the first.
        let rekeyed = crate::win32::app_search::stabilise_keys(&mut settings.app_order) | crate::win32::app_search::stabilise_keys(&mut settings.tray_pinned);
        let migrated = migrated || rekeyed;
        // Midnight Obsidian was removed (Herzbar 2.0.5): its users get the matte Obsidian Black.
        if settings.theme == "midnight" {
            settings.theme = "obsidian".into();
        }
        settings.schema = SCHEMA;
        (settings, migrated)
    }

    pub fn save(&self, db: &Db) -> Result<(), String> {
        let json = serde_json::to_string(self).map_err(|e| e.to_string())?;
        db.kv_set("settings", &json).map_err(|e| e.to_string())
    }

    /// The liquid-glass backdrop is captured only while the bar itself is drawn: Mode Clear removes it.
    pub fn uses_glass_capture(&self) -> bool {
        matches!(self.theme.as_str(), "liquid-glass" | "matte-glass") && !self.clear_mode
    }

    /// The dock's band comes off the work area: « Réserver l'espace » with a dock that stays on screen.
    /// A full-width bar reserves its band like the Windows taskbar does (maximized windows stop above it,
    /// fullscreen ones cover it and hide it), except beside the native taskbar after a restore.
    pub fn reserves_space(&self) -> bool {
        (self.window_overlap == "reserve" || (self.full_bar() && self.taskbar_mode != "native")) && !self.auto_hide_dock
    }

    /// A full-width bar: the setting on a top / bottom dock (side docks stay columns).
/// The full bar's own strip for the day timeline, logical px (Richard, 2026-12-10: « claim a bigger space … on top of
    /// the top limit of the bar … cuz rn it looks not evenly split »): the bar grows by it, the icons stay centred.
    pub const TIMELINE_STRIP: f64 = 8.0;

    /// The bar's height: the size preset, plus the timeline strip on a full horizontal bar that shows it.
    pub fn bar_height(&self) -> f64 {
        self.dock_height() + if self.full_bar() && !self.islands() && self.bar_timeline { Self::TIMELINE_STRIP } else { 0.0 }
    }

    /// The bar uses its whole screen edge: full width, or islands spread along it.
    pub fn full_bar(&self) -> bool {
        (self.full_width || self.bar_islands) && !matches!(self.position.as_str(), "left" | "right")
    }

    pub fn islands(&self) -> bool {
        self.bar_islands && self.full_bar()
    }

    /// Room the reserved band leaves on the islands' inner side, so a maximized window does not touch them.
    pub fn band_air(&self) -> f64 {
        if self.islands() { self.dock_offset.min(6.0) } else { 0.0 }
    }

    /// The dock's distance from its screen edge, logical px: a full-width bar sits flush with it.
    pub fn edge_offset(&self) -> f64 {
        if self.full_bar() && !self.islands() { 0.0 } else { self.dock_offset }
    }

    /// Dock bar height in logical pixels for the size preset.
    pub fn dock_height(&self) -> f64 {
        match self.size.as_str() {
            "xs" => 34.0,
            "compact" => 40.0,
            "large" => 58.0,
            _ => 48.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_FROST_LEVEL, MAX_CUSTOM_CSS, Settings};

    #[test]
    fn the_start_button_picture_is_only_ever_one_of_our_media_files() {
        let (s, _) = Settings::parse(r#"{"schema":7,"startButtonImagePath":"frame-17.gif","startButtonWide":true,"startButtonFit":"contain"}"#);
        assert_eq!(s.start_button_image_path.as_deref(), Some("frame-17.gif"));
        assert_eq!(s.start_button_width, 2.5);
        assert_eq!(s.start_button_fit, "contain");
        let (s, _) = Settings::parse(r#"{"schema":7,"startButtonWidth":9}"#);
        assert_eq!(s.start_button_width, 4.0);
        let (s, _) = Settings::parse(r#"{"schema":7,"startButtonImagePath":"..\lucent.db","startButtonFit":"stretch"}"#);
        assert_eq!(s.start_button_image_path, None);
        assert_eq!(s.start_button_fit, "cover");
        let d = Settings::default();
        assert_eq!((d.start_button_image_path, d.start_button_width, d.start_button_fit.as_str()), (None, 1.0, "cover"));
    }

    #[test]
    fn custom_css_is_capped_on_a_character_boundary() {
        let mut s = Settings { custom_css: "é".repeat(MAX_CUSTOM_CSS), ..Settings::default() };
        s.cap_custom_css();
        assert!(s.custom_css.len() <= MAX_CUSTOM_CSS && s.custom_css.chars().all(|c| c == 'é'));
        let (loaded, _) = Settings::parse(&format!(r#"{{"customCss":"{}"}}"#, "a".repeat(MAX_CUSTOM_CSS + 10)));
        assert_eq!(loaded.custom_css.len(), MAX_CUSTOM_CSS);
        assert!(!Settings::default().monitor_pinned, "the dock keeps following the cursor until a screen is picked");
    }

    #[test]
    fn the_window_animation_is_handed_back_to_windows_once() {
        let (s, migrated) = Settings::parse(r#"{"schema":9,"macosWindowAnimation":true,"windowAnimationStyle":"genie"}"#);
        assert!(migrated);
        assert!(!s.macos_window_animation);
        assert_eq!(s.window_animation_style, "genie", "the style he picked is kept for when he turns it back on");
        // Turned back on afterwards: kept.
        let (s, migrated) = Settings::parse(r#"{"schema":10,"macosWindowAnimation":true}"#);
        assert!(!migrated && s.macos_window_animation);
    }

    #[test]
    fn stored_app_ids_lose_their_store_version_once() {
        // What the Dell left in the restored database (2026-12-19).
        let json = r#"{"schema":8,
            "appOrder":["C:\\Users\\richa\\AppData\\Roaming\\Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar\\Outlook.lnk",
                        "c:\\program files\\windowsapps\\claude_18.35363.2.0_x64__pzs8sxrjxfjjc\\app\\claude.exe",
                        "c:\\program files\\google\\chrome\\application\\chrome.exe"],
            "trayPinned":["c:\\program files\\windowsapps\\microsoft.windowsterminal_1.25.3131.0_x64__8wekyb3d8bbwe\\windowsterminal.exe","name:Discord"]}"#;
        let (s, migrated) = Settings::parse(json);
        assert!(migrated, "rewritten ids are saved back");
        assert_eq!(s.schema, super::SCHEMA);
        assert_eq!(s.app_order, ["taskbar:outlook.lnk", r"package:claude_pzs8sxrjxfjjc\app\claude.exe", r"c:\program files\google\chrome\application\chrome.exe"]);
        assert_eq!(s.tray_pinned, [r"package:microsoft.windowsterminal_8wekyb3d8bbwe\windowsterminal.exe", "name:Discord"]);
        // Loading what was saved changes nothing more.
        let (again, migrated) = Settings::parse(&serde_json::to_string(&s).unwrap());
        assert!(!migrated);
        assert_eq!((again.app_order, again.tray_pinned), (s.app_order, s.tray_pinned));
    }

    #[test]
    fn dock_offset_and_overlap_are_clamped_and_reserve_needs_a_dock_that_stays() {
        let d = Settings::default();
        assert_eq!((d.dock_offset, d.window_overlap.as_str(), d.search_hotkey), (10.0, "float", false));
        let (s, _) = Settings::parse(r#"{"schema":8,"dockOffset":99,"windowOverlap":"half","autoHideDock":false}"#);
        assert_eq!((s.dock_offset, s.window_overlap.as_str()), (48.0, "float"));
        assert!(!s.reserves_space());
        let (s, _) = Settings::parse(r#"{"schema":8,"dockOffset":-3,"windowOverlap":"reserve","autoHideDock":false}"#);
        assert_eq!(s.dock_offset, 0.0);
        assert!(s.reserves_space());
        let (s, _) = Settings::parse(r#"{"schema":8,"windowOverlap":"reserve","autoHideDock":true}"#);
        assert!(!s.reserves_space(), "an auto-hiding dock never keeps a band of the screen");
        let (s, _) = Settings::parse(r#"{"schema":8,"fullWidth":true,"position":"bottom","autoHideDock":false}"#);
        assert!(s.reserves_space(), "a full-width bar reserves its band like the taskbar");
        let (s, _) = Settings::parse(r#"{"schema":8,"fullWidth":true,"position":"left","autoHideDock":false}"#);
        assert!(!s.reserves_space(), "a side column is not a full bar");
        let (s, _) = Settings::parse(r#"{"schema":8,"timeFormat":"24h"}"#);
        assert_eq!(s.time_format, "24h");
        let (s, _) = Settings::parse(r#"{"schema":8,"timeFormat":"25h"}"#);
        assert_eq!((s.time_format.as_str(), d.time_format.as_str()), ("auto", "auto"));
    }

    #[test]
    fn the_full_bar_grows_by_the_timeline_strip_only_when_it_shows() {
        let mut s = Settings::default();
        s.size = "medium".into();
        s.position = "bottom".into();
        s.full_width = true;
        s.bar_timeline = true;
        assert_eq!(s.bar_height(), 56.0);
        s.bar_timeline = false;
        assert_eq!(s.bar_height(), 48.0);
        s.bar_timeline = true;
        s.full_width = false;
        assert_eq!(s.bar_height(), 48.0, "the floating dock has no timeline");
        s.full_width = true;
        s.position = "left".into();
        assert_eq!(s.bar_height(), 48.0, "nor does a side bar");
    }

    #[test]
    fn islands_take_the_whole_edge_but_float_off_it() {
        let (s, _) = Settings::parse(r#"{"schema":8,"fullWidth":true,"position":"bottom","autoHideDock":false,"dockOffset":10}"#);
        assert!(!s.islands(), "a settings document from before the style keeps its bar");
        let (s, _) = Settings::parse(r#"{"schema":8,"fullWidth":true,"barIslands":true,"position":"bottom","size":"medium","autoHideDock":false,"dockOffset":10}"#);
        assert!(s.islands() && s.full_bar() && s.reserves_space() && s.full_width);
        assert_eq!((s.bar_height(), s.edge_offset(), s.band_air()), (48.0, 10.0, 6.0), "no timeline strip");
        let (s, _) = Settings::parse(r#"{"schema":8,"barIslands":true,"position":"left","dockOffset":10}"#);
        assert!(!s.islands() && !s.full_bar());
        assert_eq!(s.band_air(), 0.0);
    }

    #[test]
    fn first_launch_is_french_lucent_beige_with_hidden_taskbar() {
        let s = Settings::default();
        assert_eq!(s.language, "fr");
        assert_eq!(s.theme, "beige");
        assert!(s.win_key_menu);
        assert!(Settings::parse(r#"{"theme":"black"}"#).0.win_key_menu, "a WinGlass settings file without the key gets it on");
        assert_eq!(s.glass_frost_level, DEFAULT_FROST_LEVEL);
        assert!(s.launch_at_login);
        assert_eq!(s.taskbar_mode, "completely_hidden");
        assert_eq!(s.position, "bottom");
    }

    #[test]
    fn documents_from_v1_gain_the_new_defaults() {
        let v1 = r#"{"theme":"midnight","size":"large","position":"top","taskbarMode":"native"}"#;
        let s: Settings = serde_json::from_str(v1).expect("v1 settings parse");
        assert_eq!(s.theme, "midnight");
        assert_eq!(s.dock_height(), 58.0);
        assert_eq!(s.language, "fr");
        assert_eq!(s.glass_frost_level, DEFAULT_FROST_LEVEL);
    }

    #[test]
    fn old_auto_hide_default_migrates_to_completely_hidden_once() {
        let (s, changed) = Settings::parse(r#"{"theme":"liquid-glass","taskbarMode":"auto_hide"}"#);
        assert!(changed);
        assert_eq!(s.taskbar_mode, "completely_hidden");
        // Revision 8 hides it for everyone once, an older "native" included.
        let (s, _) = Settings::parse(r#"{"schema":7,"taskbarMode":"native"}"#);
        assert_eq!(s.taskbar_mode, "completely_hidden");
        // A current document keeps whatever the user picked, auto-hide and native (emergency hotkey) included.
        for mode in ["auto_hide", "native"] {
            let current = serde_json::to_string(&Settings { taskbar_mode: mode.into(), ..Settings::default() }).unwrap();
            let (s, changed) = Settings::parse(&current);
            assert!(!changed);
            assert_eq!(s.taskbar_mode, mode);
        }
    }

    #[test]
    fn meeting_pause_moves_to_two_minutes_and_ai_warnings_gain_a_critical_level() {
        let (s, changed) = Settings::parse(r#"{"schema":2,"automations":{"preMeetingPause":{"enabled":true,"minutes":5}}}"#);
        assert!(changed);
        assert_eq!(s.automations.pre_meeting_pause.minutes, 2);
        assert_eq!(s.automations.ai_limit_warning.threshold_percent, 85.0);
        assert_eq!(s.automations.ai_limit_warning.critical_percent, 95.0);
        // Settings saved before build 217: the alerts are on.
        assert!(s.automations.system_alerts.enabled && s.automations.system_alerts.cpu_temp_c == 90.0);
        // A custom lead time survives.
        let (s, _) = Settings::parse(r#"{"schema":2,"automations":{"preMeetingPause":{"enabled":true,"minutes":10}}}"#);
        assert_eq!(s.automations.pre_meeting_pause.minutes, 10);
        assert_eq!(Settings::default().automations.pre_meeting_pause.minutes, 2);
    }

    #[test]
    fn size_presets_map_to_dock_heights() {
        let mut s = Settings::default();
        for (size, height) in [("xs", 34.0), ("compact", 40.0), ("medium", 48.0), ("large", 58.0)] {
            s.size = size.into();
            assert_eq!(s.dock_height(), height);
        }
    }

    #[test]
    fn language_round_trips_in_camel_case() {
        let mut s = Settings::default();
        s.language = "en".into();
        s.glass_frost_level = 0.75;
        let json = serde_json::to_string(&s).expect("serialize");
        assert!(json.contains(r#""language":"en""#) && json.contains(r#""glassFrostLevel":0.75"#));
        let back: Settings = serde_json::from_str(&json).expect("parse");
        assert_eq!((back.language.as_str(), back.glass_frost_level), ("en", 0.75));
    }

    #[test]
    fn frost_presets_become_slider_levels_and_ios_glass_becomes_matte() {
        for (frost, level) in [("subtle", 0.25), ("balanced", DEFAULT_FROST_LEVEL), ("deep", 0.9)] {
            let (s, changed) = Settings::parse(&format!(r#"{{"schema":3,"theme":"ios-glass","glassFrost":"{frost}"}}"#));
            assert!(changed);
            assert_eq!((s.theme.as_str(), s.glass_frost_level), ("matte-glass", level));
            assert!(s.uses_glass_capture());
        }
        // v0.4.0's untouched 0.5 default becomes the current clear default; a picked level stays.
        let (s, changed) = Settings::parse(r#"{"schema":4,"glassFrostLevel":0.5,"launchAtLogin":false}"#);
        assert!(changed);
        assert_eq!(s.glass_frost_level, DEFAULT_FROST_LEVEL);
        assert!(!s.launch_at_login, "an existing install keeps its autostart choice");
        let (s, _) = Settings::parse(r#"{"schema":4,"glassFrostLevel":0.7}"#);
        assert_eq!(s.glass_frost_level, 0.7);
        // Schema 5's untouched 0.32 default becomes 0.2; a picked level stays.
        let (s, changed) = Settings::parse(r#"{"schema":5,"glassFrostLevel":0.32}"#);
        assert!(changed);
        assert_eq!(s.glass_frost_level, DEFAULT_FROST_LEVEL);
        let (s, _) = Settings::parse(r#"{"schema":5,"glassFrostLevel":0.45}"#);
        assert_eq!(s.glass_frost_level, 0.45);
        // A current document keeps its level (clamped) and theme.
        let (s, changed) = Settings::parse(r#"{"schema":10,"theme":"white","glassFrostLevel":3.0}"#);
        assert!(!changed);
        assert_eq!((s.theme.as_str(), s.glass_frost_level), ("white", 1.0));
        // The removed Midnight Obsidian theme loads as Obsidian Black.
        assert_eq!(Settings::parse(r#"{"schema":8,"theme":"midnight"}"#).0.theme, "obsidian");
        assert!(!s.uses_glass_capture());
    }

    #[test]
    fn only_a_fresh_install_runs_the_setup_wizard() {
        assert!(!Settings::default().has_completed_setup);
        let (s, changed) = Settings::parse(r#"{"schema":6,"theme":"midnight"}"#);
        assert!(changed && s.has_completed_setup, "an existing install skips the wizard");
        assert_eq!((s.window_animation_style.as_str(), s.glass_tint.as_str()), ("genie", "clear"));
        let (s, _) = Settings::parse(r#"{"schema":7,"hasCompletedSetup":false}"#);
        assert!(!s.has_completed_setup, "a wizard left unfinished comes back");
    }
}
