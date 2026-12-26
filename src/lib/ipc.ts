// Typed wrappers around every Tauri command and cross-window event.

import { invoke } from "@tauri-apps/api/core";
import { emit, listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AutomationSettings,
  GoogleCalendarInfo,
  UsbDrive,
  AccountStatus,
  AppEntry,
  AppAudio,
  AppHit,
  BrightnessDisplay,
  ClipItem,
  KeyboardLayoutEntry,
  FocusView,
  MicState,
  CallState,
  SyncfitSend,
  TodoistData,
  SyncfitStatus,
  SystemAlert,
  SyncthingOverview,
  SyncthingEdit,
  RecentItem,
  BrowserProfile,
  SunTimes,
  SystemDetails,
  TopProcesses,
  PathHit,
  TrayAction,
  BatteryDetails, KeepAwakeState, PowerModeName, PowerModeState, NetworkDetails,
  TrayIcon,
  TrayOutcome,
  AudioState,
  DockLayout,
  DockPosition,
  LayoutItem,
  MediaState,
  ProviderId,
  ProviderResult,
  ClaudeSessionsData,
  GeoPlace,
  Mosque,
  ScreenTimeDay,
  Settings,
  TaskbarMode,
  TelemetrySample,
  Todo,
  ToastSpec,
  WindowPreview,
  WifiNetwork,
  BtDevice,
  Desktops,
  HungApp,
  ShelfItem,
} from "../types/lucent";

/** An extra dock on another screen (« Dock sur tous les écrans »): no live glass, no auto-hide, no genie targets. */
export const isExtraDock = new URLSearchParams(window.location.search).has("extra");

export type HitRect = [number, number, number, number];

export const ipc = {
  getSettings: () => invoke<Settings>("get_settings"),
  updateSettings: (settings: Settings) => invoke<Settings>("update_settings", { settings }),
  getDockLayout: () => invoke<DockLayout>("get_dock_layout"),
  geocodeCity: (query: string, language: string) => invoke<GeoPlace[]>("geocode_city", { query, language }),
  searchMawaqitMosques: (query: string) => invoke<Mosque[]>("search_mawaqit_mosques", { query }),
  notifyNative: (title: string, body: string) => invoke<void>("notify_native", { title, body }),
  addLocalEvent: (title: string, start: string, end: string) => invoke<void>("add_local_event", { title, start, end }),
  deleteLocalEvent: (uid: string) => invoke<void>("delete_local_event", { uid }),
  /** `rects` in CSS px; `cssWidth` = window.innerWidth (the backend derives the real scale from it). */
  setHitRegions: (rects: HitRect[], captureAll: boolean, hold: boolean, cssWidth: number) =>
    invoke<void>("set_hit_regions", { rects, captureAll, hold, cssWidth }),
  /** « Windows 11 dark »: the taskbar's acrylic under the bar (`rect` CSS px, `cssWidth` = window.innerWidth), or none. */
  barBackdropHeld: () => invoke<boolean>("bar_backdrop_held"),
  onBackdropHeld: (cb: (held: boolean) => void): Promise<UnlistenFn> => listen<boolean>("backdrop:held", (e) => cb(e.payload)),
  setBarBackdrop: (rects: HitRect[], cssWidth: number, radius: number) => invoke<boolean>("set_bar_backdrop", { rects, cssWidth, radius }),
  snapDockToCursor: () => invoke<DockPosition>("snap_dock_to_cursor"),
  setDockPosition: (position: DockPosition) => invoke<void>("set_dock_position", { position }),
  setTaskbarMode: (mode: TaskbarMode) => invoke<void>("set_taskbar_mode", { mode }),
  restoreTaskbarAndQuit: () => invoke<void>("restore_taskbar_and_quit"),
  openWindow: (label: "picker" | "settings" | "setup" | "mini-player" | "arrange", tab?: string) => invoke<void>("open_window", { label, tab: tab ?? null }),
  closeWindow: async (label: "picker" | "settings" | "setup" | "mini-player" | "arrange") => {
    // Closing our own window: play the CSS exit (index.css, data-closing) before it is destroyed.
    const root = document.documentElement;
    if (root.dataset.window === label && root.dataset.closing !== "true") {
      root.dataset.closing = "true";
      const reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
      await new Promise((r) => window.setTimeout(r, reduce ? 90 : 170));
    }
    return invoke<void>("close_window", { label });
  },

  setGlassRect: (rect: HitRect) => invoke<void>("set_glass_rect", { rect }),
  overlayReady: () => invoke<void>("overlay_ready"),
  /** Show a Herzbar toast; the backend creates the toast window on demand. */
  pushToast: (spec: ToastSpec) => invoke<void>("push_toast", { spec }),
  toastTakePending: () => invoke<ToastSpec[]>("toast_take_pending"),
  toastIdle: () => invoke<void>("toast_idle"),
  /** This window shows live telemetry (a hardware tile, Quick Toggles, the Windows menu) or no longer does. */
  setTelemetryDemand: (wanted: boolean) => invoke<void>("set_telemetry_demand", { wanted }),
  setGpuDemand: (wanted: boolean) => invoke<void>("set_gpu_demand", { wanted }),
  getGlassStatus: () => invoke<string>("get_glass_status"),
  /** The signed-in user's display name, as the Windows Start menu shows it. */
  userDisplayName: () => invoke<string>("user_display_name"),
  /** The Start menu card's rect (CSS px) while open, null once closed: the desktop behind it is captured. */
  setMenuBackdrop: (rect: [number, number, number, number] | null) => invoke<void>("set_menu_backdrop", { rect, cssWidth: window.innerWidth }),

  listApps: () => invoke<AppEntry[]>("list_apps"),
  /** `px`: device pixels to render at (default 64). */
  getAppIcon: (key: string, px?: number) => invoke<string | null>("get_app_icon", { key, px }),
  /** `icon`: the dock icon's screen rect [l, t, r, b] in physical px, for the genie minimize / restore. */
  activateWindow: (hwnd: number, icon?: [number, number, number, number]) => invoke<void>("activate_window", { hwnd, icon: icon ?? null }),
  /** Pointer down on a dock icon: the genie snapshot starts before the click lands. */
  geniePrepare: (hwnd: number) => invoke<void>("genie_prepare", { hwnd }),
  /** Settings preview: a stand-in window pours into the dock and back at the current speed. */
  previewWindowAnimation: () => invoke<void>("preview_window_animation"),
  /** Each dock-listed window's icon rect (screen px): target of the title-bar minimize genie. */
  setDockIconRects: (icons: [number, [number, number, number, number]][]) => invoke<void>("set_dock_icon_rects", { icons }),
  getAppWindowPreviews: (appId: string) => invoke<WindowPreview[]>("get_app_window_previews", { appId }),
  focusAppWindow: (hwnd: number) => invoke<void>("focus_app_window", { hwnd }),
  closeAppWindow: (hwnd: number) => invoke<void>("close_app_window", { hwnd }),
  endAppTask: (hwnds: number[]) => invoke<void>("end_app_task", { hwnds }),
  /** « Arrange windows »: every screen's work area, left to right. */
  arrangeScreens: () => invoke<ArrangeScreen[]>("arrange_screens"),
  /** Windows' own Start menu (a tap of the Windows key). */
  openNativeStart: () => invoke<void>("open_native_start"),
  /** The arranged group (windows that come up together) and the key that summons it ("" when none registered). */
  arrangeGroup: () => invoke<{ hwnds: number[]; hotkey: string }>("arrange_group"),
  /** Brings the arranged group to the front; resolves to how many windows came up. */
  arrangeGroupSummon: () => invoke<number>("arrange_group_summon"),
  setupLayoutsList: () => invoke<SetupLayout[]>("setup_layouts_list"),
  setupLayoutsSet: (key: string, enabled: boolean) => invoke<void>("setup_layouts_set", { key, enabled }),
  setupLayoutsTidy: (icons = false) => invoke<[number, number, number | null]>("setup_layouts_tidy", { icons }),
  setupLayoutsUndoIcons: () => invoke<number>("setup_layouts_undo_icons"),
  /** `[hwnd, minWidth, minHeight, scale]` for each window that answers: the smallest visible size it accepts. */
  arrangeMinSizes: (hwnds: number[]) => invoke<[number, number, number, number][]>("arrange_min_sizes", { hwnds }),
  /** Moves each window onto its frame (a cell span of a grid over a screen); resolves to how many moved. */
  arrangeApply: (placements: ArrangePlacement[], together = true) => invoke<number>("arrange_apply", { placements, together }),
  /** Main dock only: lone Windows key -> `search:open` (hook installed) or Start (removed). */
  setWinKeySearch: (enabled: boolean) => invoke<void>("set_win_key_search", { enabled }),
  /** The page handled lone Windows key press `press`: without it the backend gives the key back to Windows. */
  winKeyAck: (press: number) => invoke<void>("winkey_ack", { press }),
  /** `null`: this is the latest version; else the version now downloading (it installs and relaunches Herzbar). */
  checkForUpdate: () => invoke<string | null>("check_for_update"),
  launchApp: (path: string) => invoke<void>("launch_app", { path }),
  /** « Nouvelle fenêtre »: starts the app again (a browser with its new-window switch), never focuses the open one. */
  launchNewWindow: (path: string) => invoke<void>("launch_new_window", { path }),
  /** "off", "on", or "taken" when another app already owns Alt+Space. */
  approveHotkeyStatus: () => invoke<string | null>("approve_hotkey_status"),
  micHotkeyStatus: () => invoke<string | null>("mic_hotkey_status"),
  searchHotkeyStatus: () => invoke<"off" | "on" | "taken">("search_hotkey_status"),
  openFilesWith: (path: string, files: string[]) => invoke<void>("open_files_with", { path, files }),
  pinApp: (target: string, name: string, iconKey: string) => invoke<void>("pin_app", { target, name, iconKey }),
  unpinApp: (target: string) => invoke<void>("unpin_app", { target }),
  pinPaths: (paths: string[]) => invoke<number>("pin_paths", { paths }),
  pickProgram: () => invoke<string | null>("pick_program"),
  shelfDrag: (path: string) => invoke<void>("shelf_drag", { path }),
  openTarget: (target: string) => invoke<void>("open_target", { target }),
  searchInstalledApps: (query: string) => invoke<AppHit[]>("search_installed_apps", { query }),

  audioState: () => invoke<AudioState>("audio_state"),
  /** Build 154: Windows' own sound at the current volume, as its volume flyout plays on letting go of the slider. */
  audioFeedback: () => invoke<void>("audio_feedback"),
  audioSetVolume: (volume: number) => invoke<AudioState>("audio_set_volume", { volume: Math.round(Math.min(100, Math.max(0, volume))) }),
  audioStep: (delta: number) => invoke<AudioState>("audio_step", { delta }),
  /** null toggles. */
  audioSetMute: (muted: boolean | null) => invoke<AudioState>("audio_set_mute", { muted }),
  audioSetDevice: (id: string) => invoke<AudioState>("audio_set_device", { id }),
  getAudioSessions: () => invoke<AppAudio[]>("get_audio_sessions"),
  setAppVolume: (pid: number, volume: number) => invoke<AppAudio[]>("set_app_volume", { pid, volume: Math.round(Math.min(100, Math.max(0, volume))) }),
  setAppMute: (pid: number, muted: boolean) => invoke<AppAudio[]>("set_app_mute", { pid, muted }),

  completePath: (query: string) => invoke<PathHit[]>("complete_path", { query }),
  openPath: (path: string) => invoke<void>("open_path", { path }),
  getBrightness: () => invoke<BrightnessDisplay[]>("get_brightness"),
  setBrightness: (id: string, percent: number) => invoke<BrightnessDisplay>("set_brightness", { id, percent: Math.round(Math.min(100, Math.max(0, percent))) }),

  getTrayIcons: () => invoke<TrayIcon[]>("get_tray_icons"),
  trayIconAction: (id: string, action: TrayAction) => invoke<TrayOutcome>("tray_icon_action", { id, action }),
  /** The app's own tray menu; `tray:menu-closed` follows when it is dismissed. */
  trayIconMenu: (id: string) => invoke<void>("tray_icon_menu", { id }),
  keepAwakeState: () => invoke<KeepAwakeState>("keep_awake_state"),
  batteryDetails: () => invoke<BatteryDetails>("battery_details"),
  powerMode: () => invoke<PowerModeState>("power_mode"),
  updatePending: () => invoke<boolean>("update_pending"),
  setPowerMode: (mode: PowerModeName) => invoke<PowerModeState>("set_power_mode", { mode }),
  /** Each read or change asks Windows for administrator permission once (Dell's CLI needs it). */
  dellSettings: () => invoke<{ installed: boolean; values: Record<string, string> }>("dell_settings"),
  setDellSetting: (name: string, value: string) => invoke<void>("set_dell_setting", { name, value }),
  dellInstalled: () => invoke<boolean>("dell_installed"),
  dellHelper: () => invoke<boolean>("dell_helper"),
  /** One UAC prompt either way; resolves to whether the helper task now exists. */
  setDellHelper: (on: boolean) => invoke<boolean>("set_dell_helper", { on }),
  networkDetails: () => invoke<NetworkDetails>("network_details"),
  /** `minutes`: 0 = off, null = until turned off. */
  keepAwakeSet: (minutes: number | null, display: boolean) => invoke<KeepAwakeState>("keep_awake_set", { minutes, display }),

  mediaState: () => invoke<MediaState>("media_state"),
  mediaCommand: (action: "toggle" | "pause" | "play" | "next" | "previous") => invoke<void>("media_command", { action }),
  mediaPause: () => invoke<void>("media_pause"),
  mediaOpenSource: () => invoke<string>("media_open_source"),
  mediaSeek: (positionMs: number) => invoke<void>("media_seek", { positionMs: Math.max(0, Math.round(positionMs)) }),

  /** Starts the clipboard listener on first call. */
  clipboardList: () => invoke<ClipItem[]>("clipboard_list"),
  /** "pasted" into the last focused app, or "copied" when there was none. */
  clipboardPaste: (id: number) => invoke<"pasted" | "copied">("clipboard_paste", { id }),
  clipboardPin: (id: number, pinned: boolean) => invoke<ClipItem[]>("clipboard_pin", { id, pinned }),
  clipboardDelete: (id: number) => invoke<ClipItem[]>("clipboard_delete", { id }),
  clipboardClear: () => invoke<ClipItem[]>("clipboard_clear"),
  systemDetails: () => invoke<SystemDetails>("system_details"),
  clearRam: () => invoke<number>("clear_ram"),
  micState: () => invoke<MicState>("mic_state"),
  micSetMute: (muted: boolean) => invoke<MicState>("mic_set_mute", { muted }),
  callState: () => invoke<CallState>("call_state"),
  zoomToggle: (what: "audio" | "video" | "share" | "leave") => invoke<CallState>("zoom_toggle", { what }),
  meetingState: () => invoke<MeetingState>("meeting_state"),
  meetingSet: (manual: boolean | null) => invoke<MeetingState>("meeting_set", { manual }),
  displayCount: () => invoke<number>("display_count"),
  dropCopyPaths: (paths: string[]) => invoke<void>("drop_copy_paths", { paths }),
  copyText: (text: string) => invoke<void>("copy_text", { text }),
  dropSendFolder: (paths: string[]) => invoke<number>("drop_send_folder", { paths }),
  dropTaildrop: (paths: string[], device: string) => invoke<number>("drop_taildrop", { paths, device }),
  syncfitStatus: () => invoke<SyncfitStatus>("syncfit_status"),
  syncthingOverview: () => invoke<SyncthingOverview>("syncthing_overview"),
  syncthingSetPaused: (id: string, paused: boolean) => invoke<void>("syncthing_set_paused", { id, paused }),
  syncthingRescan: (id: string) => invoke<void>("syncthing_rescan", { id }),
  syncthingSetAutoPause: (id: string, on: boolean) => invoke<void>("syncthing_set_auto_pause", { id, on }),
  syncthingAddFolder: (label: string, path: string, kind: string, devices: string[]) => invoke<string>("syncthing_add_folder", { label, path, kind, devices }),
  /** Stops syncing the folder; its files on disk stay. */
  syncthingRemoveFolder: (id: string) => invoke<void>("syncthing_remove_folder", { id }),
  syncthingEditFolder: (id: string, edit: { label?: string; kind?: string; devices?: string[] }) =>
    invoke<void>("syncthing_edit_folder", { id, label: edit.label ?? null, kind: edit.kind ?? null, devices: edit.devices ?? null }),
  syncthingStart: () => invoke<void>("syncthing_start"),
  syncthingEdits: () => invoke<SyncthingEdit[]>("syncthing_edits"),
  audioVizSubscribe: (on: boolean) => invoke<void>("audio_viz_subscribe", { on }),
  pickFolder: () => invoke<string | null>("pick_folder"),
  /** `null`: the files copied in Explorer (clipboard). */
  /** He could see it on the bar, or dismissed it; true: the send was news (one popup). */
  syncfitSeen: (seen: { shown?: string; dismissed?: string; repair?: boolean }) => invoke<boolean>("syncfit_seen", { shown: seen.shown ?? null, dismissed: seen.dismissed ?? null, repair: seen.repair ?? false }),
  /** Explorer, with the conflicted file selected. */
  syncfitConflictShow: (folder: string, path: string) => invoke<void>("syncfit_conflict_show", { folder, path }),
  syncfitSend: (paths: string[] | null) => invoke<SyncfitSend>("syncfit_send", { paths }),
  topProcesses: () => invoke<TopProcesses>("top_processes"),
  recentFiles: () => invoke<RecentItem[]>("recent_files"),
  /** Only paths from `recentFiles`; programs and scripts are revealed, never run. */
  openRecent: (path: string) => invoke<void>("open_recent", { path }),
  sunTimes: () => invoke<SunTimes>("sun_times"),
  /** One metric over a range, [ms, average] oldest first (history.rs). */
  metricHistory: (metric: string, range: string) => invoke<[number, number][]>("metric_history", { metric, range }),

  getFocusDay: (day?: string) => invoke<FocusView>("get_focus_day", { day: day ?? null }),
  getScreenTime: (day?: string) => invoke<ScreenTimeDay>("get_screen_time", { day: day ?? null }),
  setRadio: (kind: "wifi" | "bluetooth", on: boolean) => invoke<void>("set_radio", { kind, on }),
  setHotspot: (on: boolean) => invoke<void>("set_hotspot", { on }),
  /** The Keyboard tile's label now ("ENG", "中"); later changes arrive as `keyboard:layout`. */
  setKeyboardWatch: (on: boolean) => invoke<void>("set_keyboard_watch", { on }),
  keyboardLabel: () => invoke<string>("keyboard_label"),
  keyboardLayouts: () => invoke<KeyboardLayoutEntry[]>("keyboard_layouts"),
  /** Only a keyboard from `keyboardLayouts`; the backend refuses any other. */
  setKeyboardLayout: (hkl: number) => invoke<void>("set_keyboard_layout", { hkl }),
  /** Restart / shutdown must be confirmed in the UI first. */
  toggleNotifications: () => invoke<void>("toggle_notifications"),
  openWinxItem: (id: string) => invoke<void>("open_winx_item", { id }),
  powerAction: (action: "lock" | "sleep" | "restart" | "shutdown") => invoke<void>("power_action", { action }),

  getProviders: () => invoke<ProviderResult[]>("get_providers"),
  refreshProvider: (id: ProviderId) => invoke<ProviderResult>("refresh_provider", { id }),
  setSecret: (name: string, value: string) => invoke<string[]>("set_secret", { name, value }),
  getSecretNames: () => invoke<string[]>("get_secret_names"),
  /** "window" (its own window), "link" (claude://code/<id> in the app), "picked" (clicked in the app's session list) or
   *  "app" (only the app). Never a browser. */
  focusClaudeSession: (title: string, desktop: string | null, needsInput: boolean) =>
    invoke<"window" | "link" | "picked" | "app">("focus_claude_session", { title, desktop, needsInput }),
  googleDashboardClient: () => invoke<string | null>("google_dashboard_client"),
  importGoogleClient: (path: string | null) => invoke<void>("import_google_client", { path }),
  googleCalendarStatus: () => invoke<{ hasClient: boolean; signedIn: boolean }>("google_calendar_status"),
  googleCalendarLogin: () => invoke<void>("google_calendar_login"),
  googleCalendarLogout: () => invoke<void>("google_calendar_logout"),
  googleCalendars: () => invoke<GoogleCalendarInfo[]>("google_calendars"),
  setGoogleCalendarShown: (id: string, shown: boolean) => invoke<void>("set_google_calendar_shown", { id, shown }),
  accountStatus: (provider: AccountStatus["provider"]) => invoke<AccountStatus>("account_status", { provider }),
  accountLogin: (provider: AccountStatus["provider"]) => invoke<void>("account_login", { provider }),

  getLayout: () => invoke<LayoutItem[] | null>("get_layout"),
  saveLayout: (layout: LayoutItem[]) => invoke<void>("save_layout", { layout }),
  getNote: (id: string) => invoke<string>("get_note", { id }),
  saveNote: (id: string, content: string) => invoke<void>("save_note", { id, content }),
  listTodos: (list: string) => invoke<Todo[]>("list_todos", { list }),
  addTodo: (list: string, text: string) => invoke<Todo[]>("add_todo", { list, text }),
  setTodoDone: (list: string, id: number, done: boolean) => invoke<Todo[]>("set_todo_done", { list, id, done }),
  deleteTodo: (list: string, id: number) => invoke<Todo[]>("delete_todo", { list, id }),
  clearDoneTodos: (list: string) => invoke<Todo[]>("clear_done_todos", { list }),
  usbDrives: () => invoke<UsbDrive[]>("usb_drives"),
  claudeSessions: () => invoke<ClaudeSessionsData>("claude_sessions"),
  accessoriesLow: () => invoke<[string, number][]>("accessories_low"),
  claudeApprovalDecide: (id: string, allow: boolean) => invoke<void>("claude_approval_decide", { id, allow }),
  getPresenting: () => invoke<boolean>("get_presenting"),
  presentingAuto: () => invoke<boolean>("presenting_auto"),
  presentingOff: () => invoke<void>("presenting_off"),
  setPresenting: (on: boolean) => invoke<void>("set_presenting", { on }),
  todoistClose: (id: string) => invoke<ProviderResult>("todoist_close", { id }),
  /** Tasks flyout chips: [key, label] (Now, the Daily Panel's tabs, saved filters). */
  todoistViews: () => invoke<[string, string][]>("todoist_views"),
  todoistView: (key: string) => invoke<TodoistData>("todoist_view", { key }),
  /** Todoist quick add: dates, #project, p1-p4 and @labels in the text are parsed by Todoist. */
  todoistQuickAdd: (text: string) => invoke<ProviderResult>("todoist_quick_add", { text }),
  /** Open (true) or close (false) a web panel beside `anchor` ([x, y, w, h] CSS px in this window). */
  toggleWebPanel: (url: string, anchor: [number, number, number, number], width: number, height: number) =>
    invoke<boolean>("toggle_web_panel", { url, anchor, width, height }),
  usbEject: (id: string) => invoke<void>("usb_eject", { id }),
  /** Raw bytes over IPC (no JSON number array); returns the stored file name. */
  mediaFrameSave: (bytes: Uint8Array, ext: string, replace: string | null) =>
    invoke<string>("media_frame_save", bytes, { headers: { "x-ext": ext, "x-replace": replace ?? "" } }),
  mediaFrameDelete: (name: string) => invoke<void>("media_frame_delete", { name }),

  /** Rejects with "location" when Windows hides SSIDs from desktop apps (location privacy). */
  wifiNetworks: (rescan: boolean) => invoke<WifiNetwork[]>("wifi_networks", { rescan }),
  /** Rejects with "password" for a secured network Windows has no profile for. */
  wifiConnect: (ssid: string) => invoke<void>("wifi_connect", { ssid }),
  wifiConnectWithKey: (ssid: string, key: string) => invoke<void>("wifi_connect_with_key", { ssid, key }),
  wifiDisconnect: () => invoke<void>("wifi_disconnect"),
  /** Captive-portal check, like Windows' NCSI: is a sign-in page in the way? */
  networkReach: () => invoke<"online" | "portal" | "offline">("network_reach"),
  bluetoothDevices: () => invoke<BtDevice[]>("bluetooth_devices"),
  bluetoothNearby: () => invoke<BtDevice[]>("bluetooth_nearby"),
  bluetoothPair: (id: string) => invoke<void>("bluetooth_pair", { id }),
  /** Paired audio device only: `"not-audio"` error for other kinds. */
  avMixerState: () => invoke<AvMixerState>("av_mixer_state"),
  avSetBalance: (balance: number) => invoke<void>("av_set_balance", { balance: Math.round(balance) }),
  avSetInputDevice: (id: string) => invoke<void>("av_set_input_device", { id }),
  avSetInputVolume: (volume: number) => invoke<void>("av_set_input_volume", { volume: Math.round(Math.min(100, Math.max(0, volume))) }),
  avSetInputMute: (muted: boolean) => invoke<void>("av_set_input_mute", { muted }),
  avSetListen: (on: boolean) => invoke<void>("av_set_listen", { on }),
  avSetAppRoute: (pids: number[], device: string | null) => invoke<void>("av_set_app_route", { pids, device }),
  avSetDucking: (mode: number) => invoke<void>("av_set_ducking", { mode }),
  avLevelsSubscribe: (on: boolean) => invoke<void>("av_levels_subscribe", { on }),
  displaysState: () => invoke<DisplaysState>("displays_state"),
  /** Layout changes undo themselves after 15 s unless `displayConfirm`. */
  displaySetMode: (device: string, width: number, height: number, refresh: number) => invoke<void>("display_set_mode", { device, width, height, refresh }),
  displaySetOrientation: (device: string, orientation: number) => invoke<void>("display_set_orientation", { device, orientation }),
  displaySetTopology: (topology: string) => invoke<void>("display_set_topology", { topology }),
  displaySetPrimary: (device: string) => invoke<void>("display_set_primary", { device }),
  displayArrange: (places: [string, number, number][]) => invoke<void>("display_arrange", { places }),
  displaySetHdr: (device: string, on: boolean) => invoke<void>("display_set_hdr", { device, on }),
  displayDetach: (device: string) => invoke<void>("display_detach", { device }),
  stickyList: () => invoke<Sticky[]>("sticky_list"),
  stickySave: (note: Sticky) => invoke<Sticky[]>("sticky_save", { note }),
  stickyDelete: (id: string) => invoke<Sticky[]>("sticky_delete", { id }),
  stickySetPinned: (id: string, pinned: boolean) => invoke<Sticky[]>("sticky_set_pinned", { id, pinned }),
  stickyTrash: () => invoke<{ note: Sticky; deletedAt: number }[]>("sticky_trash"),
  stickyUntrash: (id: string) => invoke<Sticky[]>("sticky_untrash", { id }),
  stickyStack: () => invoke<number>("sticky_stack"),
  stickySetOut: (id: string, out: boolean) => invoke<Sticky[]>("sticky_set_out", { id, out }),
  stickyShowAll: () => invoke<number>("sticky_show_all"),
  /** Build 152: brightness and contrast of every screen, remembered per desk / away. */
  monitorProfileSave: (slot: "desk" | "away") => invoke<number>("monitor_profile_save", { slot }),
  monitorProfileApply: (slot: "desk" | "away", auto = false) => invoke<[number, number]>("monitor_profile_apply", { slot, auto }),
  windowLayoutSave: (slot: "desk" | "away") => invoke<number>("window_layout_save", { slot }),
  windowLayoutRestore: (slot: "desk" | "away") => invoke<[number, number]>("window_layout_restore", { slot }),
  healthNote: (kinds: string[]) => invoke<void>("health_note", { kinds }),
  layoutNote: (text: string) => invoke<void>("layout_note", { text }),
  diskFree: () => invoke<{ freeGb: number; totalGb: number }>("disk_free"),
  joinMeeting: (url: string) => invoke<void>("join_meeting", { url }),
  stickySetOnTop: (id: string, onTop: boolean) => invoke<Sticky[]>("sticky_set_on_top", { id, onTop }),
  stickyRestore: () => invoke<void>("sticky_restore"),
  displayConfirm: () => invoke<void>("display_confirm"),
  /** Slide `b` along the edge it shares with `a` until the marked pixels meet (undoes itself unless confirmed). */
  displayAlign: (a: string, b: string, markA: number, markB: number) => invoke<void>("display_align", { a, b, markA, markB }),
  /** Show the two guide lines for the pair (no marks: the middle of the shared edge). */
  displayAlignGuides: (a: string, b: string, markA: number | null, markB: number | null) => invoke<AlignPair>("display_align_guides", { a, b, markA, markB }),
  displayAlignGuidesHide: () => invoke<void>("display_align_guides_hide"),
  /** A layout is remembered for the displays connected now and differs from the current one. */
  displayLayoutSaved: () => invoke<boolean>("display_layout_saved"),
  displayLayoutRestore: () => invoke<void>("display_layout_restore"),
  displayRevert: () => invoke<void>("display_revert"),
  bluetoothAudioConnect: (id: string, connect: boolean) => invoke<number>("bluetooth_audio_connect", { id, connect }),
  virtualDesktops: () => invoke<Desktops>("virtual_desktops"),
  /** index = go there; step = -1 / +1; neither = new desktop. */
  switchDesktop: (target: { index?: number; step?: number }) => invoke<Desktops>("switch_desktop", { index: target.index ?? null, step: target.step ?? null }),
  appWindowCommand: (hwnd: number, action: "minimize" | "maximize") => invoke<void>("app_window_command", { hwnd, action }),
  /** CSS-px rects of the preview boxes; [] removes every live thumbnail. */
  setLiveThumbnails: (items: [number, [number, number, number, number]][]) => invoke<void>("set_live_thumbnails", { items, cssWidth: window.innerWidth }),
  hungApps: () => invoke<HungApp[]>("hung_apps"),
  /** Confirmed in the UI first. */
  endHungApp: (pid: number) => invoke<void>("end_hung_app", { pid }),
  launchAppAdmin: (path: string) => invoke<void>("launch_app_admin", { path }),
  uninstallApp: (path: string, name: string) => invoke<"started" | "removed" | "settings">("uninstall_app", { path, name }),
  appRecentFiles: (exe: string) => invoke<RecentItem[]>("app_recent_files", { exe }),
  browserProfiles: (path: string) => invoke<BrowserProfile[]>("browser_profiles", { path }),
  /** `profile` null: a new profile, to sign in with another account. */
  launchBrowserProfile: (path: string, profile: string | null) => invoke<void>("launch_browser_profile", { path, profile }),
  shelfList: () => invoke<ShelfItem[]>("shelf_list"),
  shelfAdd: (paths: string[]) => invoke<ShelfItem[]>("shelf_add", { paths }),
  /** null clears the shelf (files are never touched). */
  shelfRemove: (path: string | null) => invoke<ShelfItem[]>("shelf_remove", { path }),
  shelfOpen: (path: string) => invoke<void>("shelf_open", { path }),
  shelfCopy: (path: string | null) => invoke<void>("shelf_copy", { path }),
  /** Written to the recipes folder under %APPDATA%/lucent and shown in Explorer; returns the path. */
  exportRecipe: (name: string, recipe: object) => invoke<string>("export_recipe", { name, recipe }),
  /** Takes a diagnostic snapshot, then opens Settings on the bug report page. */
  openBugReport: () => invoke<void>("open_bug_report"),
  /** Redacted system + Herzbar state (the hotkey's snapshot when it is fresh). */
  bugReportSnapshot: () => invoke<Record<string, unknown>>("bug_report_snapshot"),
  /** Written to Downloads (redacted again) and shown in Explorer; returns the path. */
  saveBugReport: (report: string) => invoke<string>("save_bug_report", { report }),
  /** Feeds the last-50-errors ring the bug report includes. */
  reportClientError: (level: "warn" | "error", message: string) => invoke<void>("report_client_error", { level, message }),
  /** Feeds the bug report's activity trail (memory only). */
  reportAction: (what: string) => invoke<void>("report_action", { what }),
  /** Writes the settings file into Documents\\Herzbar and returns its path. */
  settingsExport: () => invoke<string>("settings_export"),
  /** Imports an exported file's text; Herzbar restarts on success. */
  settingsImport: (text: string) => invoke<void>("settings_import", { text }),
  /** Quiet updates (build 98): Herzbar builds pushes itself and waits for a click to install. */
  updatesState: () => invoke<UpdateState>("updates_state"),
  updatesInstall: () => invoke<void>("updates_install"),
  updatesCheck: () => invoke<void>("updates_check"),
  updatesSetQuiet: (on: boolean) => invoke<boolean>("updates_set_quiet", { on }),
  /** External monitors over DDC/CI (build 104): contrast, input source, a day / night brightness schedule. */
  monitorDetails: (id: string) => invoke<MonitorDetails>("monitor_details", { id }),
  monitorSetContrast: (id: string, percent: number) => invoke<void>("monitor_set_contrast", { id, percent }),
  monitorSetInput: (id: string, code: number) => invoke<void>("monitor_set_input", { id, code }),
  brightnessScheduleGet: () => invoke<BrightnessSchedule>("brightness_schedule_get"),
  brightnessScheduleSet: (schedule: BrightnessSchedule) => invoke<BrightnessSchedule>("brightness_schedule_set", { schedule }),
};

/** Events crossing window boundaries. */
export interface MonitorDetails {
  contrast: number | null;
  input: number | null;
  inputs: { code: number; name: string }[];
}

export type StickyColor = "yellow" | "green" | "pink" | "purple" | "blue" | "gray" | "charcoal";

/** Meeting mode (`meeting.rs`). */
export interface MeetingState {
  on: boolean;
  detected: boolean;
  manual: boolean | null;
  app: string | null;
  sinceMs: number | null;
}

export interface Sticky {
  id: string;
  text: string;
  color: StickyColor;
  out: boolean;
  onTop: boolean;
  bounds?: [number, number, number, number] | null;
  updated: number;
  /** Build 142: kept at the top of the panel. */
  pinned?: boolean;
  /** Build 142: the meeting that was on when the note was made. */
  context?: string;
}

export interface BrightnessSchedule {
  on: boolean;
  dayAt: string;
  day: number;
  nightAt: string;
  night: number;
}

export type UpdateState =
  | { state: "off" }
  | { state: "idle"; checkedAt: string }
  | { state: "building"; version: string; notes: string[] }
  | { state: "ready"; version: string; setup: string; notes: string[] }
  | { state: "installing"; version: string }
  | { state: "failed"; reason: string }
  | { state: "unavailable"; reason: string };

export interface AppEvents {
  "stickies:changed": Sticky[];
  "settings:changed": Settings;
  "dock:position-changed": DockPosition;
  "dock:layout": DockLayout;
  "dock:fullscreen": boolean;
  /** The PC is locked or its screens are off: nobody sees any page. The dock does not slide away for it. */
  "presence:away": boolean;
  /** Dock auto-hidden (pointer left); only the dock window slides away for it. */
  "dock:autohide": boolean;
  /** An extra dock (window label) auto-hidden or revealed. */
  "dock:autohide-extra": [string, boolean];
  /** Backend watchdog: a hold (flyout, preview, drag) outlived the pointer, the buttons and focus in the dock with
   *  this label, which then closes what it has open. */
  "dock:release-holds": string;
  "layout:changed": { source: string; layout: LayoutItem[] };
  "provider:update": ProviderResult;
  "telemetry:sample": TelemetrySample;
  /** `coverKept`: the cover did not change and was left out (`thumbnail` is null); keep the current one. */
  "media:state": MediaState & { coverKept?: boolean };
  /** The live spectrum (win32/audio_viz.rs): 16 band levels and the bass energy, 0..255, about 30 per second. */
  "audio:spectrum": { b: number[]; bass: number };
  "clipboard:changed": ClipItem[];
  "audio:state": AudioState;
  "account:connected": AccountStatus;
  "glass:frame": number;
  "glass:panel": number;
  "apps:foreground": number;
  /** Every foreground switch: a Claude window (app, browser tab, terminal running Claude Code) is in front, and the
   *  session it shows when it is a popped-out session window (else null: any session). */
  "claude:foreground": { claude: boolean; session: string | null };
  "sessions:jump": null;
  "now:quick-add": null;
  /** Syncthing folders syncing now (pulls and uploads), from its event stream; null when none. */
  "syncthing:progress": import("./syncProgress").SyncProgress | null;
  /** Text or a link dragged over the bar (`bar_drop.rs`); `text` only on the drop. */
  "bar:text-drag": { phase: "enter" | "over" | "leave" | "drop"; text: string | null; position: { x: number; y: number } | null };
  /** HSHELL_FLASH: this window asks for attention. */
  "apps:flash": number;
  /** Presenting mode on / off (Ctrl+Alt+Shift+P, the bar menu). */
  "presenting:changed": boolean;
  "presenting:auto": boolean;
  /** The foreground input language / IME mode changed: the new label. */
  "keyboard:layout": string;
  "call:state": CallState;
  "meeting:changed": MeetingState;
  /** syncfit's widget.json changed (backend watches its folder). */
  "syncfit:status": SyncfitStatus;
  "syncthing:changed": null;
  /** Claude sessions as they change (this PC's watched, rec-dev's long-polled). */
  "claude:sessions": ClaudeSessionsData;
  "system:alert": SystemAlert;
  "displays:changed": number;
  /** A taskbar window appeared, closed, minimized / restored or was retitled (shell hook). */
  "apps:windows": null;
  /** A volume arrived or was removed (USB widget re-lists). */
  "usb:changed": null;
  /** Win+1 … Win+9 (1-9) and Win+0 (10): open or focus the dock's Nth app. */
  "winkey:digit": number;
  /** The Windows key physically down / up (Win+digit on): the bar shows its number badges while held. */
  "winkey:held": boolean;
  "keepawake:update": KeepAwakeState;
  "updates:state": UpdateState;
  "tray:menu-closed": null;
  /** An app changed its tray icon or hover text; `iconPng` only when the picture is another one. `exe` is lower case. */
  "tray:live": { exe: string; tip: string | null; iconPng?: string };
  /** The laptop panel's brightness changed outside Herzbar (Fn keys, Windows' slider), in percent. */
  "brightness:changed": number;
  /** The launcher index changed (app installed / removed); payload = app count. */
  "apps-index-updated": number;
  "toast:push": ToastSpec;
  "settings:navigate": string;
  "automation:test": { rule: keyof AutomationSettings };
  "automation:test-result": { rule: string; ok: boolean; message: string };
  "automation:reset": null;
  /** The floating music player stopped moving: its outer rect, screen physical px (the dock checks for a drop). */
  "miniplayer:dropped": { x: number; y: number; width: number; height: number };
  /** The dock took the floating player back (it was dropped on the bar). */
  "miniplayer:attach": null;
  /** The music tile was pulled out of the bar: detach it into the floating player. */
  "miniplayer:detach": null;
  /** A lone Windows key press (backend `win_key`): the Herzbar menu (`winKeyMenu`) toggles, or the Search widget opens. */
  /** `target`: the dock label on the cursor's screen, the one that opens its menu. */
  "winkey:press": { press: number; target: string };
  "av:levels": AvLevels;
  /** Alt+Space (`searchHotkey`): the dock with this label, on the cursor's screen, opens its search. */
  "search:summon": string;
}

export function on<K extends keyof AppEvents>(event: K, handler: (payload: AppEvents[K]) => void): Promise<UnlistenFn> {
  return listen<AppEvents[K]>(event, (e) => handler(e.payload));
}

export function broadcast<K extends keyof AppEvents>(event: K, payload: AppEvents[K]): Promise<void> {
  return emit(event, payload);
}

/** Subscribe inside a React effect: returns a cleanup that handles the async unlisten. */
export function subscribe<K extends keyof AppEvents>(event: K, handler: (payload: AppEvents[K]) => void): () => void {
  let disposed = false;
  let unlisten: UnlistenFn | null = null;
  void on(event, handler).then((fn) => {
    if (disposed) fn();
    else unlisten = fn;
  });
  return () => {
    disposed = true;
    if (unlisten) unlisten();
  };
}

export function errorMessage(err: unknown): string {
  if (typeof err === "string") return err;
  if (err instanceof Error) return err.message;
  return JSON.stringify(err);
}

/** Dock parts that want the lone Windows key (Start button, Search widget): the hook stays installed while at
 * least one of them holds it, and Start opens as usual once none does. */
let winKeyUsers = 0;
let winKeyAnswer: (() => void) | null = null;
export function acquireWinKey(): () => void {
  if (winKeyUsers++ === 0) {
    void ipc.setWinKeySearch(true).catch(() => undefined);
    // Every press is answered: a page that stopped answering (crashed, hung) gets Start handed back to Windows.
    winKeyAnswer = subscribe("winkey:press", ({ press }) => void ipc.winKeyAck(press).catch(() => undefined));
  }
  return () => {
    if (--winKeyUsers > 0) return;
    void ipc.setWinKeySearch(false).catch(() => undefined);
    winKeyAnswer?.();
    winKeyAnswer = null;
  };
}

/** « Run as administrator » applies to desktop apps: not to internet shortcuts, web apps or Store apps. */
export const canElevate = (path: string, exe?: string | null) =>
  !/\.url$/i.test(path) && !(/^shell:/i.test(path) && /_crx_|!/.test(path)) && !/\\WindowsApps\\/i.test(exe ?? "");

/** « Audio & Video » page, Audio tab (`av_mixer_state`). */
export interface AvEndpoint {
  id: string;
  name: string;
  isDefault: boolean;
}
export interface AvMixerState {
  outputs: AvEndpoint[];
  inputs: AvEndpoint[];
  /** -100 (left) … 100 (right); null on a mono output. */
  balance: number | null;
  inputVolume: number;
  inputMuted: boolean;
  /** « Listen to this device »; null when unreadable. */
  listen: boolean | null;
  apps: (AppAudio & { route: string | null })[];
  /** Per-app routing works on this Windows build. */
  routing: boolean;
  /** 0 mute others, 1 reduce 80 %, 2 reduce 50 %, 3 do nothing. */
  ducking: number;
}
/** Peaks 0..1; `apps` keyed by process id. */
export interface AvLevels {
  output: number;
  input: number;
  apps: Record<string, number>;
}

/** « Audio & Video » page, Video tab (`displays_state`). */
export interface DisplayMonitor {
  device: string;
  name: string;
  internal: boolean;
  primary: boolean;
  x: number;
  y: number;
  width: number;
  height: number;
  refresh: number;
  /** 0 landscape, 1 portrait, 2 landscape flipped, 3 portrait flipped. */
  orientation: number;
  resolutions: [number, number][];
  refreshes: number[];
  hdrSupported: boolean;
  hdrOn: boolean;
  brightnessId: string | null;
  brightness: number | null;
}
export interface AlignPair {
  sideways: boolean;
  lenA: number;
  lenB: number;
  markA: number;
  markB: number;
  lines: [number, number, number, number][];
}
export interface DisplaysState {
  monitors: DisplayMonitor[];
  topology: "extend" | "clone" | "internal" | "external" | "";
  /** Seconds before the last display change undoes itself; 0 = none pending. */
  pending: number;
}

/** One display setup (the set of connected displays) and its remembered window layout. */
export interface SetupLayout {
  key: string;
  label: string;
  enabled: boolean;
  windows: number;
  icons: number;
  current: boolean;
}

export interface ArrangeScreen {
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  primary: boolean;
  /** 1 = 100 %. */
  scale: number;
}

export interface ArrangePlacement {
  hwnd: number;
  screen: string;
  cols: number;
  rows: number;
  col: number;
  row: number;
  colSpan: number;
  rowSpan: number;
}
