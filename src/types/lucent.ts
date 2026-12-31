// Shared TypeScript contracts between the Rust backend and every lucent window.

import type { ComponentType } from "react";
import type { LucideIcon } from "lucide-react";
import type { MotionSpeed, MotionStyle } from "../lib/spring";

// ---------------------------------------------------------------- themes & sizes

/** beige + obsidian … cerulean: matte bars in the app-icon tile colours, each with its own app icon. */
export type ThemeId =
  | "liquid-glass" | "matte-glass" | "white" | "beige" | "black"
  | "obsidian" | "cobalt" | "purple" | "teal" | "frost" | "rose" | "orange" | "cerulean"
  /** Fully transparent: no fill on the bar or its pills, only a hairline; icons and text sit on the wallpaper. */
  | "transparent"
  /** The Windows 11 dark taskbar: DWM acrylic (the desktop behind it blurred and tinted), flat tiles. */
  | "windows-dark";
/** Extra small · Small (`compact`, its historic id) · Medium · Large. */
export type SizePreset = "xs" | "compact" | "medium" | "large";
export type DockPosition = "bottom" | "top" | "left" | "right";
export type TaskbarMode = "native" | "auto_hide" | "completely_hidden";
export type Language = "fr" | "en" | "es" | "ar" | "de" | "tr" | "ja" | "pt" | "it" | "ru" | "ko" | "zh" | "nl" | "fa";
/** « Window Animation Style » (genie.rs `Style`): "none" = instant, no transition at all. */
export type WindowAnimationStyle = "genie" | "pop" | "glide" | "windows" | "none";
/** Genie length preset: fast 190 ms, normal 260 ms, smooth 340 ms (other styles scale with it). */
export type WindowAnimationSpeed = "fast" | "normal" | "smooth";
export type GlassTint = "clear" | "azure" | "violet" | "mint" | "smoke" | "rose" | "amber" | "ocean";

export interface ThemeTokens {
  id: ThemeId;
  scheme: "dark" | "light";
  surface: string;
  border: string;
  card: string;
  /** Hairline drawn inside every widget card. */
  cardBorder: string;
  cardHover: string;
  text: string;
  muted: string;
  faint: string;
  track: string;
  backdrop: string;
  menu: string;
  shadow: string;
  usesGlassShader: boolean;
}

export interface SizeTokens {
  id: SizePreset;
  height: number;
  /** Vertical capsule padding (card height = height − 2 × padding). */
  padding: number;
  /** Horizontal capsule padding (along the bar). */
  padX: number;
  gap: number;
  unit: number;
  radius: number;
  cardRadius: number;
  icon: number;
  font: number;
  small: number;
  large: number;
}

// ---------------------------------------------------------------- settings (mirrors storage/settings.rs)

export interface WorldClock {
  label: string;
  timeZone: string;
}

export interface AutomationSettings {
  preMeetingPause: { enabled: boolean; minutes: number };
  aiLimitWarning: { enabled: boolean; thresholdPercent: number; criticalPercent: number; horizonHours: number };
  revenueMilestone: { enabled: boolean; milestones: number[] };
  renewalReminder: { enabled: boolean; hours: number; keywords: string[] };
  /** Alerts for problems that last (build 217). */
  systemAlerts: { enabled: boolean; cpuTempC: number; memoryPercent: number; minutes: number; diskFreeGb: number };
}

/** A problem that lasts, sent every minute while it does. `key`: "cpu", "memory" or "disk C:"; `since` (ms) names the episode. */
export interface SystemAlert {
  key: string;
  since: number;
  value: number;
  detail: string | null;
}

export interface ProviderSettings {
  leetcodeUsername: string;
  githubUsername: string;
  xUsername: string;
  youtubeChannelId: string;
  instagramUserId: string;
  tiktokUsername: string;
  gmailAddress: string;
  apiCounterUrl: string;
  apiCounterJsonPath: string;
  apiCounterLabel: string;
  weatherLatitude: number;
  weatherLongitude: number;
  weatherCity: string;
  weatherFahrenheit: boolean;
  weatherAutoLocation: boolean;
  revenueGoal: number;
  deepseekBudget: number;
  grokBudget: number;
  useLocalCliCredentials: boolean;
  pollMinutes: number;
  todoistFilter: string;
  ntfyServer: string;
  claudeSessionsUrl: string;
  /** Drop verbs: folder files dropped on the bar can be copied into, its label, and the Taildrop device. */
  dropFolder: string;
  dropFolderLabel: string;
  taildropDevice: string;
  stackFeeds: StackLink[];
}

/** A Stack feed or a web panel: a stable id, a display name and an https URL. */
export interface StackLink {
  id: string;
  name: string;
  url: string;
}

export interface Settings {
  theme: ThemeId;
  size: SizePreset;
  position: DockPosition;
  monitor: string | null;
  /** Picked in Settings › Dock: the dock stays on `monitor` instead of following the cursor to other screens. */
  monitorPinned: boolean;
  taskbarMode: TaskbarMode;
  hideOnFullscreen: boolean;
  /** Show the dock only while the desktop is in front (hidden over every app window). */
  desktopOnly?: boolean;
  /** Over a fullscreen app, a still cursor resting 650 ms at the docked edge peeks the dock (off by default). */
  fullscreenDwellReveal: boolean;
  dockAllMonitors: boolean;
  /** « Verre liquide sur tous les écrans »: extra docks get their own live capture (more CPU / RAM). */
  glassAllMonitors: boolean;
  /** « Masquer automatiquement le dock »: slides away when the cursor leaves, back at the screen edge. */
  autoHideDock: boolean;
  /** macOS genie when a dock window minimizes / restores; off = Windows' own animation. */
  macosWindowAnimation: boolean;
  /** Live DWM thumbnails in hover previews, and the Windows 11 dark acrylic: bisect switches (2026-12-10). */
  liveThumbnails: boolean;
  /** Amber ring around the window a session jump brings up (win32/highlight.rs). */
  highlightAfterJump: boolean;
  /** Toasts when « Sync my edits » sends a document's edits and when they are synced. */
  syncPauseToasts: boolean;
  /** How the bar moves: springs that swing a little, or the same without any swing; and how fast. */
  barMotion: MotionStyle;
  barMotionSpeed: MotionSpeed;
  /** Live spectrum of what is playing (music tile, flyout, floating player). */
  musicVisualizer: boolean;
  /** Minutes the music tile stays once nothing plays, unless a music app is open; 0 = always (absent: 5). */
  musicHideMinutes?: number;
  acrylicBackdrop: boolean;
  windowAnimationStyle: WindowAnimationStyle;
  windowAnimationSpeed: WindowAnimationSpeed;
  /** Dock glass tint (shader ambient palette); cover-art colours take over while Ambiance Musique plays. */
  glassTint: GlassTint;
  /** First-launch Setup Wizard finished (false only on a fresh install). */
  hasCompletedSetup: boolean;
  simulation: boolean;
  doNotDisturb: boolean;
  launchAtLogin: boolean;
  /** « Mode économie (PC peu puissant) »: glass at 15 fps, slower hardware sampling. On by default on a low-end PC. */
  ecoMode: boolean;
  accent: string;
  language: Language;
  /** « Clair ↔ Givré »: 0 ultra-clear optical glass .. 1 deep matte frost (liquid-glass themes). */
  glassFrostLevel: number;
  /** « Mode Clear »: no bar background, each widget floats in its own capsule. */
  clearMode: boolean;
  /** « Ambiance Musique »: soft glow tinted by the playing track's cover art. */
  musicAmbiance: boolean;
  /** « Effet de bulle »: the capsule swells under the cursor (every theme). */
  glassBulge: boolean;
  /** « Visible dans les captures »: liquid glass over a still desktop snapshot so the dock shows in screenshots. */
  captureVisible: boolean;
  /** Module Manager: widget modules switched off (hidden from the dock and the picker; layout kept). */
  disabledModules: string[];
  /** "all" = every app window on the dock; "monitor" = only windows on the dock's monitor. */
  appsScope: "all" | "monitor";
  /** Dock app icons in this order (app ids); the others follow in their usual order. */
  appOrder: string[];
  /** How many app icons the dock shows (0 = all). */
  appsMax: number;
  /** Percent per wheel notch over a dock app icon: 1, 2 or 5. */
  appVolumeStep: number;
  /** A lone Windows key press opens Herzbar search instead of Start. */
  winKeySearch: boolean;
  /** A lone Windows key press opens Herzbar's Start menu instead of Windows' (wins over `winKeySearch`). */
  winKeyMenu: boolean;
  /** The Start button and a lone Windows key open Windows' own Start menu (default on; wins over `winKeyMenu`). */
  nativeStart?: boolean;
  /** Win+1 … Win+0 open the bar's apps (default on), independent of winKeyMenu. */
  winKeyDigits?: boolean;
  /** Alt+Space opens Herzbar search (off by default: Windows' window menu and PowerToys Run use it). */
  searchHotkey: boolean;
  /** The microphone mute shortcut (build 162), e.g. "Ctrl+Alt+F9"; empty: Win+Alt+M. */
  micHotkey?: string;
  /** The shortcut that approves the shown Claude request (build 165); empty: Win+Alt+Y. */
  approveHotkey?: string;
  /** "float": windows go under the dock; "reserve": maximized windows stop above it (never with auto-hide). */
  windowOverlap: "float" | "reserve";
  /** Distance between the dock and its screen edge, logical px (0..48). */
  dockOffset: number;
  /** Top / bottom dock spans the whole screen edge with square corners, flush with it, like the Windows taskbar. */
  fullWidth: boolean;
  /** Bar style « Islands »: separate capsules around a centre pill (top / bottom bar). Wins over `fullWidth`. */
  barIslands?: boolean;
  /** « Contour », every theme: border, inner lip, tile rings and glass rim on the bar (on by default). */
  barOutline: boolean;
  barTimeline: boolean;
  /** Kinds left off the timeline (`TimelineKind` in lib/timeline.ts), and tomorrow in an evening with nothing left. */
  timelineHide?: string[];
  timelineTomorrow?: boolean;
  edgeGlow: boolean;
  /** The bell at the end of the bar: Windows' notification panel (on by default). */
  barNotifications?: boolean;
  /** Full bar: widgets on automatic size use spare room to show more (on by default). */
  growWidgets: boolean;
  /** Contexts: "auto" (two or more screens = at the desk), or pinned to "desk" / "away". */
  barContext: "auto" | "desk" | "away";
  /** Meeting mode: presenting mode on by itself during calls. */
  privateInCalls: boolean;
  /** Build 121: one text size, one-colour icons at rest on the full bar. */
  quietBar?: boolean;
  /** Build 133: the microphone / output a call switches to (endpoint ids; empty = leave as is). */
  callInput?: string;
  callOutput?: string;
  /** Clock format: "auto" follows the language, "12h" / "24h" in any language. */
  timeFormat: "auto" | "12h" | "24h";
  /** Start button picture: a stored media file name (wgmedia://), null = the default mark. */
  startButtonImagePath: string | null;
  /** Start button width in square tiles (1..4), dragged from its edge. */
  startButtonWidth: number;
  /** Settings › Avancé « CSS personnalisé »: the user's stylesheet, applied to the docks only (<= 32 KB). */
  customCss: string;
  webPanels: StackLink[];
  /** Tray apps shown on the bar beside the chevron, in order: lower-case exe path, or `name:<name>`. */
  trayPinned: string[];
  /** How the picture fills the Start button. */
  startButtonFit: "cover" | "contain";
  /** Dock corner radius in px; cards stay concentric (radius − padding). */
  dockRadius: number;
  /** Liquid-glass refraction multiplier, 0.5 .. 2 (1 = calibrated). */
  glassRefraction: number;
  pomodoroFocusMinutes: number;
  pomodoroBreakMinutes: number;
  worldClocks: WorldClock[];
  automations: AutomationSettings;
  providers: ProviderSettings;
  prayer: PrayerSettings;
}

export type PrayerKey = "fajr" | "sunrise" | "dhuhr" | "asr" | "maghrib" | "isha";

export interface PrayerSettings {
  source: "mawaqit" | "city";
  mosqueSlug: string;
  mosqueName: string;
  city: string;
  latitude: number;
  longitude: number;
  /** Aladhan method: 3 MWL, 12 UOIF, 2 ISNA, 4 Umm al-Qura. */
  method: number;
  /** 0 (off), 5, 10 or 15. */
  reminderMinutes: number;
  alerts: PrayerKey[];
  chime: boolean;
  nativeToasts: boolean;
}

export interface PrayerDay {
  date: string;
  /** "HH:MM" in PrayerKey order. */
  times: string[];
  /** Mawaqit iqama for the 5 prayers: "+10" or "HH:MM". */
  iqama: string[] | null;
}

export interface PrayerData {
  source: "mawaqit" | "city";
  name: string;
  city: string;
  method: number;
  days: PrayerDay[];
  offline: boolean;
}

export interface GeoPlace {
  name: string;
  country: string;
  admin: string;
  latitude: number;
  longitude: number;
}

export interface Mosque {
  slug: string;
  name: string;
  location: string;
}

export interface DockLayout {
  position: DockPosition;
  dockHeight: number;
  popoverSpace: number;
  edgeMargin: number;
  scaleFactor: number;
  monitorName: string | null;
}

// ---------------------------------------------------------------- widgets

export type Span = "1x1" | "2x1" | "3x1" | "auto";

export type WidgetCategory = "Taskbar" | "Today" | "Monitor" | "Files" | "AI" | "Developer" | "Social" | "Business";

export interface LayoutItem {
  instanceId: string;
  widgetId: string;
  span: Span;
  /** Contexts: shown only at the desk or only away from it (absent: always). */
  only?: "desk" | "away";
  /** Build 134, layout memory: the size chosen while away from the desk (absent: same as `span`). */
  awaySpan?: Span;
  /** Build 238: always this size, on every screen (absent: automatic, `span` is only where it starts from). */
  always?: Span;
  /** What the tile shows, picked in its right-click menu. AI usage (build 240): the keys of its two limits (absent: the
   *  first two). CPU (build 241): the readings beside it, `CPU_EXTRAS` (absent: memory and GPU). */
  rows?: string[];
  /** AI usage (build 245): the limit its smallest size shows, by key, or "codex" (absent: the fullest one). */
  small?: string;
}

export interface WidgetProps {
  instance: LayoutItem;
  span: Span;
  preview?: boolean;
}

export interface WidgetDefinition {
  id: string;
  name: string;
  description: string;
  category: WidgetCategory;
  sizes: Span[];
  defaultSize: Span;
  /** Largest size it takes by itself on a bar with room to spare (absent: its largest): beyond it, nothing more shows. */
  growTo?: Span;
  icon: LucideIcon;
  keywords: string[];
  providerId?: ProviderId;
  /** What the module reads or changes on this PC (Module Manager badges). */
  capabilities?: Capability[];
  component: ComponentType<WidgetProps>;
}

/** Module capability badges (Settings › Modules). */
export type Capability =
  | "clipboard:read"
  | "system:audio"
  | "system:display"
  | "system:power"
  | "system:windows"
  | "system:network"
  | "system:devices"
  | "fs:read"
  | "fs:appdata"
  | "network:fetch"
  | "account:token";

// ---------------------------------------------------------------- providers

export type ProviderId =
  | "claude"
  | "chatgpt"
  | "gemini"
  | "grok"
  | "deepseek"
  | "glm"
  | "stripe"
  | "polar"
  | "dodo"
  | "datafast"
  | "gmail"
  | "x"
  | "youtube"
  | "instagram"
  | "tiktok"
  | "github"
  | "leetcode"
  | "api_counter"
  | "weather"
  | "calendar"
  | "prayer"
  | "todoist"
  | "github_prs"
  | "ntfy"
  | "stack_feeds";

export type ProviderStatus = "unconfigured" | "ok" | "error" | "simulated";

export interface ProviderResult<T = unknown> {
  id: ProviderId;
  status: ProviderStatus;
  data: T | null;
  error: string | null;
  fetchedAt: number;
  /** When `data` was fetched: older than `fetchedAt` while the service fails and the last good data stays (build 216). */
  dataAt?: number | null;
}

export interface UsageTier {
  key: string;
  label: string;
  percent: number;
  resetsAt: string | null;
  windowSeconds: number | null;
}

export interface AiUsageData {
  provider: string;
  plan: string | null;
  tiers: UsageTier[];
  balance?: number;
  budget?: number;
  currency?: string;
}

export interface RevenueData {
  provider: string;
  currency: string;
  total30d: number;
  previous30d: number;
  net30d: number;
  deltaPercent: number;
  daily: number[];
  goal: number;
}

export interface GmailData {
  unread: number;
  today: number;
  account: string;
}

export interface SocialData {
  followers: number;
  deltaToday: number;
  handle: string;
  metric: "followers" | "subscribers";
}

export interface GithubData {
  login: string;
  weeks: number[][];
  total: number;
  notifications: number;
  notificationsMore: boolean;
}

export interface LeetcodeData {
  username: string;
  solved: number;
  easy: number;
  medium: number;
  hard: number;
  streak: number;
  maxStreak: number;
}

export interface ApiCounterData {
  value: number;
  deltaToday: number;
  label: string;
}

export interface WeatherHour {
  time: string;
  temp: number | null;
  code: number | null;
  precip: number | null;
}

export interface WeatherData {
  city: string;
  /** The city is the internet connection's approximate place (IP lookup), not the one chosen in Settings. */
  located?: boolean;
  /** Why the approximate location was not used (the lookup failed). */
  locationNote?: string | null;
  unit: "F" | "C";
  current: number | null;
  code: number | null;
  isDay: boolean;
  high: number | null;
  low: number | null;
  hourly: WeatherHour[];
  /** 7 days, today first. */
  daily?: WeatherDay[];
}

export interface WeatherDay {
  date: string;
  code: number | null;
  high: number | null;
  low: number | null;
}

export interface CalendarEvent {
  uid: string;
  title: string;
  start: string;
  end: string;
  allDay: boolean;
  location: string | null;
  url: string | null;
  calendar: string | null;
  /** Part of a repeating series (RRULE). */
  recurring?: boolean;
  /** Google Calendar events: video link, the calendar's id and color, « show as free ». */
  join?: string | null;
  calendarId?: string;
  color?: string | null;
  free?: boolean;
  /** Guests besides him; an invitation he has not answered. */
  withOthers?: boolean;
  unanswered?: boolean;
  source?: "google";
}

export interface GoogleCalendarInfo {
  id: string;
  name: string;
  color: string | null;
  primary: boolean;
  shown: boolean;
}

export interface CalendarData {
  events: CalendarEvent[];
  /** Google failed while other sources still answered. */
  googleError?: string | null;
}

// ---------------------------------------------------------------- native data

export interface AppWindow {
  hwnd: number;
  title: string;
  isMinimized: boolean;
  isActive: boolean;
}

export interface AppEntry {
  id: string;
  name: string;
  exePath: string | null;
  iconKey: string;
  pinnedPath: string | null;
  /** What Open / New window / Pin launch: the pin, the exe, or a web app's Start entry. */
  launchPath: string | null;
  windows: AppWindow[];
  isActive: boolean;
}

/** Taskbar-style hover preview of one app window. */
export interface WindowPreview {
  hwnd: number;
  title: string;
  isMinimized: boolean;
  isActive: boolean;
  /** PNG data URL; null when minimized or nothing could be rendered. */
  thumbnail: string | null;
}

export interface AudioDevice {
  id: string;
  name: string;
  isDefault: boolean;
}

/** Default playback endpoint (WASAPI), pushed as "audio:state" on every change. */
export interface AudioState {
  available: boolean;
  /** 0–100 */
  volume: number;
  muted: boolean;
  deviceId: string;
  deviceName: string;
  devices: AudioDevice[];
}

/** One app in the per-app volume mixer (all of its WASAPI sessions). */
export interface AppAudio {
  pid: number;
  pids: number[];
  exe: string;
  /** Empty for the system-sounds session. */
  name: string;
  iconKey: string;
  isSystem: boolean;
  active: boolean;
  volume: number;
  muted: boolean;
}

/** A notification-area (tray) app, forwarded to its real tray icon on click. */
export interface TrayIcon {
  id: string;
  name: string;
  exe: string;
  /** `settings.trayPinned` key: the exe without a Store app's version folder (backend `stable_key`). */
  key?: string;
  /** PNG data URL: what the app shows right now when Herzbar heard it, else its exe's icon. */
  iconPng: string | null;
  /** The hover text Windows would show right now, once the app said one (build 236). */
  tip?: string | null;
  isHiddenOverflow: boolean;
  /** False: Herzbar does not close it (anti-cheat). Absent before build 229. */
  canQuit?: boolean;
  /** lucent's own entry: the dock handles Open / Settings / Quit itself. */
  isSelf: boolean;
}

/** Keep awake (SetThreadExecutionState held by Herzbar). */
/** The Network panel's details (win32/telemetry.rs `network_details`). */
export interface NetworkDetails {
  kind: "wifi" | "ethernet" | "disconnected";
  adapter: string | null;
  description: string | null;
  ipv4: string | null;
  gateway: string | null;
  linkMbps: number | null;
}

/** The Battery panel's details (win32/battery.rs). Unknown values are null. */
export interface BatteryDetails {
  present: boolean;
  percent: number | null;
  onAc: boolean;
  charging: boolean;
  secondsLeft: number | null;
  rateWatts: number | null;
  voltage: number | null;
  designMwh: number | null;
  fullMwh: number | null;
  remainingMwh: number | null;
  healthPercent: number | null;
  cycleCount: number | null;
  chemistry: string | null;
}

/** Windows' power mode (Settings › Power & battery), one per power source. */
export type PowerModeName = "efficiency" | "balanced" | "performance";
export interface PowerModeState {
  ac: PowerModeName | "unknown";
  dc: PowerModeName | "unknown";
  onAc: boolean;
  /** Dell Optimizer's Start-menu shortcut, when installed. */
  dellOptimizer: string | null;
}

export interface KeepAwakeState {
  active: boolean;
  /** Unix ms when it turns itself off; null while active = until turned off. */
  untilMs: number | null;
  /** The screen stays on too. */
  display: boolean;
}

export type TrayAction = "menu" | "open" | "settings" | "quit";

export type TrayOutcome = "focused" | "invoked" | "launched" | "shown" | "closed" | "terminated" | "stillOpen";

/** A local path typed in the launcher, or one of its completions. */
export interface PathHit {
  path: string;
  name: string;
  isDir: boolean;
  /** The typed path itself (not a completion). */
  exact: boolean;
}

/** A display whose brightness can be changed (WMI panel or DDC/CI monitor). */
export interface BrightnessDisplay {
  id: string;
  name: string;
  internal: boolean;
  percent: number;
}

/** Integrated launcher result (Start Menu / Desktop / packaged Store apps / App Paths). */
export interface AppHit {
  name: string;
  /** .lnk / .url / .exe / `shell:AppsFolder\<AUMID>`, also the icon key. */
  path: string;
  kind: "shortcut" | "packaged" | "app";
  folder: string | null;
}

export interface AccountStatus {
  provider: "claude" | "chatgpt" | "gemini";
  connected: boolean;
  source: "cli" | "manual" | "none";
  cliInstalled: boolean;
  detail: string | null;
}

export interface MediaState {
  available: boolean;
  title: string;
  artist: string;
  album: string;
  status: "Playing" | "Paused" | "Stopped" | "Closed" | "Opened" | "Changing" | "Unknown" | "";
  sourceApp: string;
  isLiner: boolean;
  thumbnail: string | null;
  canNext: boolean;
  canPrevious: boolean;
  /** Seek bar: 0 when the player reports no timeline. `positionMs` was true at `positionAt` (Unix ms). */
  durationMs: number;
  positionMs: number;
  positionAt: number;
  canSeek: boolean;
  /** Nothing has played for `musicHideMinutes` and no music app is open. */
  resting?: boolean;
}

/** Clipboard history item (`clipboard:changed`). */
export interface ClipItem {
  id: number;
  kind: "text" | "image";
  /** First 400 characters (text items). */
  text: string;
  chars: number;
  /** PNG data URL, at most 240 px (image items). */
  thumb: string | null;
  width: number;
  height: number;
  pinned: boolean;
  at: number;
}

/** « Micro » widget (`mic_state`). */
/** Meeting mode: who holds the microphone and camera (backend win32/calls.rs). */
export interface CallState {
  active: boolean;
  /** "Teams", "Zoom", "Browser" (Meet and the like), … */
  app: string | null;
  /** When the call app took the microphone (Unix ms). */
  sinceMs: number | null;
  camera: boolean;
  /** Granola holds the microphone. */
  recording: boolean;
  /** Windows' own microphone mute. */
  muted: boolean;
  /** Zoom calls: Zoom's own mute, from its Mute/Unmute button (null when not found). Build 118. */
  zoomMuted?: boolean | null;
  /** Zoom calls: Zoom's camera is on (its Start/Stop Video button). */
  zoomVideo?: boolean | null;
}

/** syncfit (backend win32/syncfit.rs): its widget.json, as Herzbar read it. */
export interface SyncfitItem {
  path: string;
  state: string;
  reason: string | null;
  /** A finished sentence about a file that was sent (SyncFit kit 7), e.g. as last saved because it is open. */
  note?: string | null;
}
export interface SyncfitSend {
  seq: number | null;
  /** One send's start and end records share it (syncfit last-send.json). */
  id: string | null;
  at: string | null;
  deadlineAt: string | null;
  finishedAt: string | null;
  itemsOmitted: number;
  /** "explorer" | "lucent" | "drop-window" | "cli" */
  source: string | null;
  files: number | null;
  /** null while the send runs (or if it was killed: see deadlineAt). */
  exit: number | null;
  queued: number;
  /** state: queued | refused | cancelled | uncertain | skipped */
  items: SyncfitItem[];
  error: string | null;
  /** While it has no result: its process still runs. */
  alive?: boolean;
}
export interface SyncfitConflict {
  /** The synced folder's label, and the path inside it. */
  folder: string;
  path: string;
}
export interface SyncfitStatus {
  found: boolean;
  supported: boolean;
  heartbeatAt: string | null;
  staleAfterS: number;
  stopping: boolean;
  peerConnected: boolean | null;
  /** null: unknown (show « unknown », never 0). */
  queue: { items: number; bytes: number; oldestAt: string | null; sending: boolean } | null;
  lastReceiptAt: string | null;
  lastError: { at: string | null; message: string } | null;
  lastSend: SyncfitSend | null;
  canSend: boolean;
  sendProblem: string | null;
  /** Ids of sends dismissed here or on syncfit's own icon. */
  dismissed?: string[];
  repair?: "fine" | "installing" | "needed";
  /** Files changed in two places, both copies kept; null: not known. `complete` false: not every folder was looked at. */
  conflicts?: { count: number; complete: boolean; items: SyncfitConflict[] } | null;
}

export interface MicState {
  available: boolean;
  name: string;
  muted: boolean;
  volume: number;
  /** Peak 0..1, non-zero only while some app is capturing. */
  level: number;
  /** Apps capturing right now. */
  inUse: string[];
  /** Apps holding the camera right now (build 149). */
  camera?: string[];
}

/** Top CPU / Top RAM tiles (`top_processes`). */
export interface TopProcesses {
  cpu: { name: string; percent: number; processes: number }[];
  memory: { name: string; bytes: number; processes: number }[];
}

/** « Récemment ouverts » (`recent_files`). */
export interface RecentItem {
  path: string;
  name: string;
  isDir: boolean;
  openedAt: number;
}

/** A Chromium browser profile (`browser_profiles`): `dir` is its folder under « User Data ». */
export interface BrowserProfile {
  dir: string;
  name: string;
}

/** Sunrise / sunset (`sun_times`), Unix ms; null in polar night / midnight sun. */
export interface SunDay {
  sunrise: number | null;
  sunset: number | null;
  solarNoon: number;
  polar: "day" | "night" | "";
}
export interface SunTimes {
  today: SunDay;
  tomorrow: SunDay;
}

/** A removable or external USB drive (`usb_drives`); `id` is the device to eject. */
export interface UsbDrive {
  id: string;
  letter: string;
  label: string;
  freeBytes: number;
  totalBytes: number;
}

/** System monitor flyout snapshot (`system_details`). */
export interface SystemDetails {
  cores: number[];
  topMemory: { name: string; bytes: number; processes: number }[];
  drives: { root: string; freeGb: number; totalGb: number; tempC?: number | null }[];
  /** Thermal zones under their firmware names, hottest first. */
  temps?: { name: string; celsius: number }[];
  /** Every GPU; `tempC` and `fanRpm` only when its driver reports them. Absent before build 215. */
  gpus?: { name: string; load: number | null; tempC: number | null; fanRpm: number | null }[];
  gpuName: string | null;
}

export interface RadioStatus {
  wifi: boolean | null;
  bluetooth: boolean | null;
  hotspot: boolean | null;
}

/** One installed keyboard (Keyboard tile list). `hkl` goes back as is to `setKeyboardLayout`. */
export interface KeyboardLayoutEntry {
  hkl: number;
  /** ISO 639-2, uppercased ("FRA"). */
  code: string;
  /** The language in its own words ("Français (France)"). */
  name: string;
  /** The foreground app types with it. */
  active: boolean;
}

export interface TelemetrySample {
  ts: number;
  cpuPercent: number;
  ramUsedGb: number;
  ramTotalGb: number;
  ramPercent: number;
  cpuTempC: number | null;
  netUpBps: number;
  netDownBps: number;
  hasBattery: boolean;
  batteryPercent: number | null;
  /** The battery is filling. */
  charging: boolean;
  /** On mains power; with `charging` false, a charge limit is holding the battery. Absent before build 214. */
  onAc?: boolean;
  diskFreeGb: number;
  diskTotalGb: number;
  keyboardLayout: string;
  radios: RadioStatus;
  /** Interface carrying the default route. */
  networkType: "ethernet" | "wifi" | "disconnected";
  /** Friendly adapter name ("Ethernet", "Wi-Fi 2"…) when connected. */
  networkAdapter: string | null;
  /** Busiest GPU engine (Task Manager's GPU figure); null without GPU counters. */
  gpuPercent: number | null;
  vramUsedGb: number | null;
  vramTotalGb: number | null;
  /** Windows holds the processor back because of heat: its limit in percent, 0 when it names none. Null = not limited. */
  heatLimit?: number | null;
  /** Connected to Wi-Fi without internet: its web page wants a sign-in, or there simply is none (build 221). */
  netBlocked?: "signIn" | "noInternet" | null;
}

export interface ScreenTimeApp {
  app: string;
  domain: string | null;
  seconds: number;
}

/** Build 150: today's focus numbers (focus.rs). The score is the share of screen time spent in stays of 2+ minutes. */
export interface FocusView {
  score: number | null;
  switchesPerHour: number | null;
  longestS: number;
  deepS: number;
  activeS: number;
  interrupter: string | null;
  interrupterGlances: number;
}

export interface ScreenTimeDay {
  day: string;
  totalSeconds: number;
  hourly: number[];
  topApps: ScreenTimeApp[];
}

export interface Todo {
  id: number;
  listId: string;
  text: string;
  done: boolean;
  position: number;
  createdAt: number;
}

// ---------------------------------------------------------------- toasts & events

export type ToastAction =
  | { kind: "open"; target: string }
  | { kind: "window"; label: "settings" | "picker" }
  /** Answer a Claude session's permission request (build 164). */
  | { kind: "approve"; id: string; allow: boolean }
  /** « Dismiss » on a failed syncfit send (build 232). */
  | { kind: "syncfit-dismiss"; id: string }
  | { kind: "dismiss" };

export interface ToastSpec {
  id: string;
  title: string;
  subtitle?: string;
  kind?: "calendar" | "ai" | "revenue" | "renewal" | "system" | "prayer" | "monitor";
  actionLabel?: string;
  action?: ToastAction;
  /** Second pill (e.g. « Résilier » next to « Garder »). */
  secondaryLabel?: string;
  secondaryAction?: ToastAction;
  durationMs?: number;
}

export interface UpcomingEvent {
  event: CalendarEvent;
  minutesUntil: number;
  startTimeFormatted: string;
}

export interface CalendarTick {
  now: number;
  upcoming: UpcomingEvent[];
}

// ---------------------------------------------------------------- quick settings lists, desktops, tasks, shelf

export interface WifiNetwork {
  ssid: string;
  /** 0..100 */
  signal: number;
  secured: boolean;
  connected: boolean;
  /** Windows has a saved profile: one click connects. */
  saved: boolean;
}

export interface BtDevice {
  id: string;
  name: string;
  kind: "audio" | "mouse" | "keyboard" | "phone" | "controller" | "computer" | "other";
  connected: boolean;
  /** false = seen nearby, not paired yet. */
  paired: boolean;
  /** Battery in percent, when the device reports one to Windows (build 155). */
  battery?: number | null;
}

export interface Desktops {
  /** Task View order; "" = unnamed (« Bureau n »). */
  names: string[];
  current: number;
}

export interface HungApp {
  pid: number;
  name: string;
  title: string;
  iconKey: string;
}

export interface ShelfItem {
  path: string;
  name: string;
  isDir: boolean;
}

// ---------------------------------------------------------------- my stack

export interface TodoistTask {
  id: string;
  content: string;
  due: string | null;
  overdue: boolean;
  /** Todoist API priority: 4 = p1 (urgent) … 1 = p4. */
  priority: number;
  url: string;
  /** The real due date when `due` is the day to start (multi-day work). */
  deadline?: string | null;
  labels?: string[];
  /** The filter section it came from ("Due now", "Started, due later", "Undated"), when the filter has sections. */
  section?: string | null;
}

export interface ClaudeSession {
  id: string;
  title: string;
  project: string;
  state: "waiting" | "working" | "done" | "idle";
  since: string | null;
  idleS: number;
  url: string | null;
  /** On this PC (read by Herzbar itself), not from the status URL. */
  local?: boolean;
  /** Its Remote Control id, and the session that started it (id or title) when it is a child. */
  bridge?: string | null;
  /** The Claude app's id for it (« local_<uuid> »), opened with claude://code/<id>. */
  desktop?: string | null;
  parent?: string | null;
  parentTitle?: string | null;
  /** What it last asked of him (a question, a tool waiting for permission, or its reply's first line); this PC only. */
  ask?: string | null;
  /** A permission prompt the bar can answer (build 158): its id, the tool and what it wants to do. */
  approval?: { id: string; tool: string; summary: string; change?: string | null } | null;
  /** The command that opens it again in a terminal of its own machine (build 216). */
  resume?: string | null;
  /** Tokens in its context after its last answer, and the number at which it compacts when that is known (build 217). */
  contextTokens?: number | null;
  compactsAt?: number | null;
}

export interface ClaudeSessionsData {
  sessions: ClaudeSession[];
  generatedAt: string;
  /** The status URL failed while this PC's sessions were still read. */
  remoteError?: string | null;
  /** When the status URL last answered (ms). */
  remoteAt?: number | null;
}

export interface TodoistData {
  total: number;
  overdue: number;
  tasks: TodoistTask[];
}

export type CiState = "pass" | "fail" | "running" | "none";

export interface PullRequest {
  number: number;
  title: string;
  url: string;
  repo: string | null;
  draft: boolean;
  review: "approved" | "changes_requested" | "review_required" | null;
  ci: CiState;
}

export interface GithubPrsData {
  open: number;
  failing: number;
  running: number;
  reviewRequested: number;
  prs: PullRequest[];
}

export interface NtfyMessage {
  id: string;
  /** Unix seconds. */
  time: number;
  title: string | null;
  message: string;
  priority: number;
  tags: string[];
  url: string | null;
}

export interface NtfyData {
  messages: NtfyMessage[];
}

export type FeedStatus = "ok" | "warn" | "alert" | "idle";

export interface StackFeedData {
  title: string | null;
  value: string | null;
  unit: string | null;
  status: FeedStatus;
  detail: string | null;
  url: string | null;
  items: Array<{ title: string; detail: string | null; status: FeedStatus; url: string | null }>;
  totalItems: number;
}

export interface StackFeedsData {
  feeds: Array<{ id: string; name: string; data: StackFeedData | null; error: string | null }>;
}

/** Syncthing (win32/syncthing.rs): one folder as the Sync folders panel shows it. */
export interface SyncthingFolder {
  id: string;
  label: string;
  path: string;
  type: "sendonly" | "sendreceive" | "receiveonly" | string;
  paused: boolean;
  /** syncfit's own folder: shown read-only, never changed. */
  locked: boolean;
  state: string;
  completion: number | null;
  needItems: number;
  errors: number;
  lastScan: string | null;
  lastFile: string | null;
  lastFileAt: string | null;
  devices: string[];
  /** « Sync my edits » is on here. */
  autoPause: boolean;
  /** The Office document Herzbar follows here right now. */
  edit: SyncthingEdit | null;
  /** Syncthing's first file error (« path: message ») when errors > 0. */
  errorText: string | null;
  /** Every listed error is a file another app holds open. */
  errorsOpenElsewhere?: boolean;
}

/** An open (or just closed) Office document whose edits Herzbar pushes through Syncthing (« Sync my edits »). */
export interface SyncthingEdit {
  id: string;
  label: string;
  file: string;
  /** editing: open, nothing new on disk · saving: OneDrive is writing it · syncing: rescanned, going out · closed:
   * waiting for OneDrive's last write. */
  phase: "editing" | "saving" | "syncing" | "closed";
}

export interface SyncthingDevice {
  id: string;
  name: string;
  connected: boolean;
}

export interface SyncthingOverview {
  folders: SyncthingFolder[];
  devices: SyncthingDevice[];
  /** Seconds since Syncthing started (null: not known). */
  uptimeS?: number | null;
}
