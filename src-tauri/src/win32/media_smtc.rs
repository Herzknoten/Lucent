//! Windows System Media Transport Controls (GlobalSystemMediaTransportControlsSessionManager).
//!
//! A dedicated MTA thread owns every WinRT object. When Windows says something changed (and on a slow
//! poll besides, see `poll_every`) it enumerates *all* media sessions (`GetSessions()`), picks the one
//! to show, emits `media:state` when anything changes, and executes transport commands sent over a channel.
//!
//! Session choice: Windows' "current" session is frequently a background browser tab, so Liner
//! (tryliner.fun) wins whenever it has a session (playing first, then paused) before any other
//! player is considered (see `session_rank`).
//!
//! Liner is Electron/Chromium, which needs three kinds of resilience (see `win32/liner.rs`):
//! * metadata goes transiently empty during crossfades -> fall back to the player's window title,
//!   then to the last valid metadata, and keep the previous cover until the new one arrives;
//! * transport commands the renderer does not acknowledge within 250 ms (or reports as
//!   unsupported) are re-sent as hardware media keys through `SendInput`;
//! * a player with no SMTC session at all is still shown from its window title.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use once_cell::sync::OnceCell;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Storage::Streams::{DataReader, InputStreamOptions};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
    VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
};

use super::{liner, presence};

/// How long Liner's renderer gets to acknowledge a transport command before media keys are sent.
const ACK_TIMEOUT: Duration = Duration::from_millis(250);
const ACK_POLL: Duration = Duration::from_millis(25);
/// How long the previous metadata / cover stay on screen while a crossfade reports nothing.
const CROSSFADE_HOLD: Duration = Duration::from_secs(6);
/// Chromium may publish the new title before the new cover: keep re-reading for this long.
const COVER_REFRESH: Duration = Duration::from_secs(4);
/// A track without a cover is asked again at every look for this long, then only at `SLOW_POLL`.
const COVER_RETRY: Duration = Duration::from_secs(10);
/// The rate before Windows' change events were used, still the fastest: for Liner, a cover on its way, and whenever
/// the events cannot be trusted.
const FAST_POLL: Duration = Duration::from_secs(1);
/// A running Liner without a media session: only its window title says what plays, and that raises no event.
const LINER_POLL: Duration = Duration::from_secs(3);
/// The safety net under the change events.
const SLOW_POLL: Duration = Duration::from_secs(10);
/// A track change comes as several events within a moment (title gone, new title, cover): look once they are in.
const SETTLE: Duration = Duration::from_millis(300);
/// This many changes found by the slow poll without an event: the events are not to be trusted on this PC.
const MISSED_LIMIT: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    TogglePlayPause,
    Pause,
    Play,
    Next,
    Previous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    Playing,
    Paused,
    Stopped,
    Closed,
    Opened,
    Changing,
    #[default]
    Unknown,
}

impl Status {
    fn from_winrt(status: PlaybackStatus) -> Status {
        match status {
            PlaybackStatus::Playing => Status::Playing,
            PlaybackStatus::Paused => Status::Paused,
            PlaybackStatus::Stopped => Status::Stopped,
            PlaybackStatus::Closed => Status::Closed,
            PlaybackStatus::Opened => Status::Opened,
            PlaybackStatus::Changing => Status::Changing,
            _ => Status::Unknown,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Status::Playing => "Playing",
            Status::Paused => "Paused",
            Status::Stopped => "Stopped",
            Status::Closed => "Closed",
            Status::Opened => "Opened",
            Status::Changing => "Changing",
            Status::Unknown => "Unknown",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaState {
    pub available: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// "Playing" | "Paused" | "Stopped" | "Closed" | "Opened" | "Changing" | "Unknown"
    pub status: String,
    pub source_app: String,
    /// The source is the Liner desktop player (drives the badge and artwork click).
    pub is_liner: bool,
    pub thumbnail: Option<String>,
    pub can_next: bool,
    pub can_previous: bool,
    /// Seek bar: track length and position at `position_at` (Unix ms); 0 when the player reports no timeline.
    pub duration_ms: i64,
    pub position_ms: i64,
    pub position_at: i64,
    pub can_seek: bool,
    /// Nothing has played for the time set in the settings and no music app is open: the bar's music tile steps aside.
    pub resting: bool,
}

struct Request {
    command: MediaCommand,
    reply: Sender<Result<(), String>>,
}

/// What a media session event was about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    /// Sessions came or went.
    Sessions,
    /// Title, artist or cover.
    Properties,
    /// Play state, timeline, which session is current.
    Other,
    /// Herzbar moved the position itself (`seek`): look closely for a moment, as after a command.
    Seek,
}

enum Message {
    Request(Request),
    Changed(Change),
}

static SENDER: OnceCell<parking_lot::Mutex<Sender<Message>>> = OnceCell::new();
static LATEST: OnceCell<parking_lot::Mutex<MediaState>> = OnceCell::new();

pub fn latest() -> MediaState {
    LATEST.get().map(|m| m.lock().clone()).unwrap_or_default()
}

/// The shown session is playing. Without the copy of the whole state, cover included, that `latest` makes.
pub fn is_playing() -> bool {
    LATEST.get().is_some_and(|m| m.lock().status == "Playing")
}

pub fn send(command: MediaCommand) -> Result<(), String> {
    let sender = SENDER.get().ok_or("media service not running")?.lock().clone();
    let (tx, rx) = mpsc::channel();
    sender.send(Message::Request(Request { command, reply: tx })).map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "media command timed out".to_string())?
}

// ---------------------------------------------------------------------------------------------
// Pure decision logic (unit tested)
// ---------------------------------------------------------------------------------------------

/// Players made for music, by a word of their app id that begins like this. Not browsers or video players: a paused video
/// is not music waiting to go on. Anything with « music » in its id counts too (Apple Music, YouTube Music, QQMusic…).
const MUSIC_APPS: [&str; 26] = [
    "spotify", "itunes", "tidal", "deezer", "qobuz", "soundcloud", "ytmdesktop", "foobar2000", "winamp", "aimp", "plexamp", "cider", "roon", "dopamine", "strawberry",
    "clementine", "mediamonkey", "audirvana", "feishin", "pandora", "kugou", "kuwo", "kwmusic", "napster", "lxmusic", "nuclear",
];
/// YouTube Music and Spotify installed from Chrome or Edge: only the web app's id says so.
const MUSIC_WEB_APPS: [&str; 2] = ["cinhimbnkkaeohfgghhklpknlkffjgod", "pjibgclleladliembfgfagdaldikeohf"];

pub fn is_music_app(aumid: &str) -> bool {
    let id = aumid.to_ascii_lowercase();
    liner::is_liner_aumid(aumid)
        || id.contains("music")
        || MUSIC_WEB_APPS.iter().any(|w| id.contains(w))
        || id.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| MUSIC_APPS.iter().any(|m| word.starts_with(m)))
}

/// Since when each open session has not been playing, and which of them that has been too long for (`limit`, None: never).
/// A music app never rests.
fn rest(quiet: &mut HashMap<String, Instant>, sessions: &[(String, Status)], now: Instant, limit: Option<Duration>) -> HashSet<String> {
    let playing = |app: &str| sessions.iter().any(|(a, s)| a == app && *s == Status::Playing);
    quiet.retain(|app, _| sessions.iter().any(|(a, _)| a == app) && !playing(app));
    for (app, _) in sessions.iter().filter(|(a, _)| !playing(a)) {
        quiet.entry(app.clone()).or_insert(now);
    }
    let Some(limit) = limit else { return HashSet::new() };
    quiet.iter().filter(|(app, since)| now.duration_since(**since) >= limit && !is_music_app(app)).map(|(app, _)| app.clone()).collect()
}

/// What `rest` said at the last look: the commands go to the session that is shown.
static RESTED: parking_lot::Mutex<Option<HashSet<String>>> = parking_lot::Mutex::new(None);

/// Lower is better. Liner playing, Liner paused, then every other player.
pub fn session_rank(aumid: &str, status: Status) -> u8 {
    match (liner::is_liner_aumid(aumid), status) {
        (true, Status::Playing) => 0,
        (true, Status::Paused) => 1,
        (false, Status::Playing) => 2,
        (false, Status::Paused) => 3,
        (true, _) => 4,
        (false, _) => 5,
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub aumid: String,
    pub status: Status,
    /// This is the session Windows itself reports as current (tie-breaker within a rank).
    pub is_current: bool,
    /// Paused for too long (`rest`): after every other one, so a paused music app shows instead.
    pub rested: bool,
}

/// Index of the session to present, or `None` when there are no sessions.
pub fn pick_session(candidates: &[Candidate]) -> Option<usize> {
    candidates
        .iter()
        .enumerate()
        .min_by_key(|(index, c)| (c.rested, session_rank(&c.aumid, c.status), !c.is_current, *index))
        .map(|(index, _)| index)
}

/// What can be observed about a session before / after a transport command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Observed {
    pub status: Status,
    pub track: String,
    pub position: i64,
    pub updated: i64,
}

/// Did the player visibly react to `command`?
pub fn acknowledged(command: MediaCommand, before: &Observed, after: &Observed) -> bool {
    match command {
        MediaCommand::TogglePlayPause => after.status != before.status,
        MediaCommand::Pause => after.status != Status::Playing,
        MediaCommand::Play => after.status == Status::Playing,
        MediaCommand::Next | MediaCommand::Previous => after != before,
    }
}

/// Should the hardware media key be dispatched as a fallback?
///
/// `capable`: the session advertises the control. `accepted`: `Try…Async` returned true.
/// `acked`: the state change was observed within the timeout. `status`: playback status now.
/// The play/pause key is a toggle, so it is only sent when it moves towards the requested state.
pub fn needs_media_key(command: MediaCommand, capable: bool, accepted: bool, acked: bool, status: Status) -> bool {
    if capable && accepted && acked {
        return false;
    }
    match command {
        MediaCommand::Pause => status == Status::Playing,
        MediaCommand::Play => status != Status::Playing,
        MediaCommand::TogglePlayPause | MediaCommand::Next | MediaCommand::Previous => true,
    }
}

pub fn media_key_for(command: MediaCommand) -> VIRTUAL_KEY {
    match command {
        MediaCommand::TogglePlayPause | MediaCommand::Pause | MediaCommand::Play => VK_MEDIA_PLAY_PAUSE,
        MediaCommand::Next => VK_MEDIA_NEXT_TRACK,
        MediaCommand::Previous => VK_MEDIA_PREV_TRACK,
    }
}

/// Metadata to show for a Liner session: the session's own when it has a title, else the window
/// title, else the last valid metadata while it is still fresh.
pub fn resolve_metadata(
    session: (&str, &str, &str),
    window: Option<(String, String)>,
    held: Option<(&str, &str, &str)>,
) -> (String, String, String) {
    let (title, artist, album) = session;
    if !title.trim().is_empty() {
        return (title.to_string(), artist.to_string(), album.to_string());
    }
    if let Some((track, window_artist)) = window {
        let artist = if window_artist.is_empty() { artist.to_string() } else { window_artist };
        return (track, artist, album.to_string());
    }
    match held {
        Some((t, a, al)) => (t.to_string(), a.to_string(), al.to_string()),
        None => (String::new(), artist.to_string(), album.to_string()),
    }
}

/// What decides how soon the thread looks again by itself.
#[derive(Clone, Copy, Default)]
struct Look<'a> {
    /// A media session is shown, with this status.
    session: Option<&'a str>,
    is_liner: bool,
    /// A Liner process has a window.
    liner_running: bool,
    /// A cover is on its way, or a command was just sent.
    settling: bool,
    /// Every change event is registered and none was missed.
    events: bool,
    away: bool,
}

/// Pure: how long until the next look when no change event comes first.
fn poll_every(l: Look) -> Duration {
    if l.settling {
        return FAST_POLL;
    }
    match l.session {
        // Only with events: they end this wait when it plays again, coming back does not.
        Some("Paused" | "Stopped" | "Closed") if l.away && l.events => SLOW_POLL,
        // Liner's title fallback and crossfades are caught by looking often, not by events.
        Some(_) if l.is_liner || !l.events => FAST_POLL,
        None if !l.events => FAST_POLL,
        None if l.liner_running => LINER_POLL,
        _ => SLOW_POLL,
    }
}

/// Pure: a change event moves the next look (`due`) to when its burst is in, never closer to the `last` one than the
/// fast poll, so a player that reports its position all the time costs no more than polling did.
fn due_after_change(now: Instant, last: Instant, due: Instant) -> Instant {
    due.min((now + SETTLE).max(last + FAST_POLL))
}

// ---------------------------------------------------------------------------------------------
// WinRT plumbing
// ---------------------------------------------------------------------------------------------

/// The manager's change events, taken off again on drop. The handlers run on threads of Windows' own and only post.
struct ManagerEvents {
    manager: GlobalSystemMediaTransportControlsSessionManager,
    sessions: i64,
    current: i64,
}

impl ManagerEvents {
    fn new(manager: &GlobalSystemMediaTransportControlsSessionManager, tx: &Sender<Message>) -> Option<Self> {
        let (a, b) = (tx.clone(), tx.clone());
        let sessions = manager
            .SessionsChanged(&TypedEventHandler::new(move |_, _| {
                let _ = a.send(Message::Changed(Change::Sessions));
                Ok(())
            }))
            .ok()?;
        let current = manager
            .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                let _ = b.send(Message::Changed(Change::Other));
                Ok(())
            }))
            .map_err(|_| manager.RemoveSessionsChanged(sessions))
            .ok()?;
        Some(Self { manager: manager.clone(), sessions, current })
    }
}

impl Drop for ManagerEvents {
    fn drop(&mut self) {
        let _ = self.manager.RemoveSessionsChanged(self.sessions);
        let _ = self.manager.RemoveCurrentSessionChanged(self.current);
    }
}

/// One session's change events. Every session has them, not only the shown one: which one is shown depends on the
/// play state of all.
struct SessionEvents {
    session: GlobalSystemMediaTransportControlsSession,
    playback: Option<i64>,
    properties: Option<i64>,
    timeline: Option<i64>,
}

impl SessionEvents {
    fn new(session: GlobalSystemMediaTransportControlsSession, tx: &Sender<Message>) -> Self {
        let (a, b, c) = (tx.clone(), tx.clone(), tx.clone());
        let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = a.send(Message::Changed(Change::Other));
            Ok(())
        }));
        let properties = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = b.send(Message::Changed(Change::Properties));
            Ok(())
        }));
        let timeline = session.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = c.send(Message::Changed(Change::Other));
            Ok(())
        }));
        Self { playback: playback.ok(), properties: properties.ok(), timeline: timeline.ok(), session }
    }

    fn complete(&self) -> bool {
        self.playback.is_some() && self.properties.is_some() && self.timeline.is_some()
    }
}

impl Drop for SessionEvents {
    fn drop(&mut self) {
        if let Some(token) = self.playback {
            let _ = self.session.RemovePlaybackInfoChanged(token);
        }
        if let Some(token) = self.properties {
            let _ = self.session.RemoveMediaPropertiesChanged(token);
        }
        if let Some(token) = self.timeline {
            let _ = self.session.RemoveTimelinePropertiesChanged(token);
        }
    }
}

fn list_sessions(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
) -> windows::core::Result<Vec<GlobalSystemMediaTransportControlsSession>> {
    let list = manager.GetSessions()?;
    Ok((0..list.Size()?).filter_map(|i| list.GetAt(i).ok()).collect())
}

fn send_media_key(key: VIRTUAL_KEY) -> Result<(), String> {
    let input = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    let inputs = [input(KEYEVENTF_EXTENDEDKEY), input(KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP)];
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() { Ok(()) } else { Err("the media key could not be sent".into()) }
}

fn session_status(session: &GlobalSystemMediaTransportControlsSession) -> Status {
    session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .map(Status::from_winrt)
        .unwrap_or_default()
}

fn session_aumid(session: &GlobalSystemMediaTransportControlsSession) -> String {
    session.SourceAppUserModelId().map(|s| s.to_string()).unwrap_or_default()
}

fn observe(session: &GlobalSystemMediaTransportControlsSession) -> Observed {
    let track = session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.join())
        .map(|p| format!("{}|{}", p.Title().map(|s| s.to_string()).unwrap_or_default(), p.Artist().map(|s| s.to_string()).unwrap_or_default()))
        .unwrap_or_default();
    let timeline = session.GetTimelineProperties().ok();
    Observed {
        status: session_status(session),
        track,
        position: timeline.as_ref().and_then(|t| t.Position().ok()).map(|p| p.Duration).unwrap_or(0),
        updated: timeline.as_ref().and_then(|t| t.LastUpdatedTime().ok()).map(|t| t.UniversalTime).unwrap_or(0),
    }
}

/// Every session plus the index of the one to present.
fn choose_session(manager: &GlobalSystemMediaTransportControlsSessionManager) -> Option<(GlobalSystemMediaTransportControlsSession, String)> {
    let current = manager.GetCurrentSession().ok().map(|s| session_aumid(&s));
    let mut sessions = list_sessions(manager).unwrap_or_default();
    // GetSessions can momentarily lag behind GetCurrentSession; never lose the current one.
    if sessions.is_empty() {
        sessions.extend(manager.GetCurrentSession().ok());
    }
    let candidates: Vec<Candidate> = sessions
        .iter()
        .map(|s| {
            let aumid = session_aumid(s);
            let is_current = current.as_deref() == Some(aumid.as_str());
            let status = session_status(s);
            // Just started again: shown at once, before `rest` hears of it.
            let rested = status != Status::Playing && RESTED.lock().as_ref().is_some_and(|r| r.contains(&aumid));
            Candidate { status, is_current, aumid, rested }
        })
        .collect();
    let index = pick_session(&candidates)?;
    let aumid = candidates[index].aumid.clone();
    Some((sessions.swap_remove(index), aumid))
}

fn read_thumbnail(session: &GlobalSystemMediaTransportControlsSession, browser: bool) -> Option<String> {
    let props = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let reference = props.Thumbnail().ok()?;
    let stream = reference.OpenReadAsync().ok()?.join().ok()?;
    let content_type = stream.ContentType().map(|c| c.to_string()).unwrap_or_default();
    let size = stream.Size().unwrap_or(0);
    if size > MAX_COVER_BYTES as u64 {
        return None;
    }
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    let mut bytes = Vec::new();
    if size > 0 {
        reader.SetInputStreamOptions(InputStreamOptions::ReadAhead).ok()?;
        let loaded = reader.LoadAsync(size as u32).ok()?.join().ok()?;
        bytes.resize(loaded as usize, 0);
        reader.ReadBytes(&mut bytes).ok()?;
    } else {
        // Some players publish their cover as a stream of unknown length (Size() = 0), which used to be dropped: the
        // likely reason Dotify's art showed in Windows' controls but not here (#22). Read it in chunks until it ends.
        reader.SetInputStreamOptions(InputStreamOptions::Partial).ok()?;
        loop {
            let n = reader.LoadAsync(64 * 1024).ok()?.join().ok()? as usize;
            if n == 0 {
                break;
            }
            let start = bytes.len();
            bytes.resize(start + n, 0);
            reader.ReadBytes(&mut bytes[start..]).ok()?;
            if bytes.len() > MAX_COVER_BYTES {
                return None;
            }
        }
    }
    if bytes.is_empty() {
        return None;
    }
    if browser && is_logo(&bytes) {
        return None;
    }
    // Unknown bytes keep the old default: WebView2 sniffs the real type of an <img> data URL anyway.
    let mime = image_mime(&bytes)
        .map(str::to_string)
        .or_else(|| content_type.starts_with("image/").then_some(content_type))
        .unwrap_or_else(|| "image/png".to_string());
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

/// Largest cover read from a media session.
const MAX_COVER_BYTES: usize = 8 * 1024 * 1024;

/// Browsers, by a word of their app id that begins like this. Firefox's id is only the hash of its install folder.
const BROWSERS: [&str; 15] = [
    "vivaldi", "chrome", "chromium", "msedge", "firefox", "308046b0af4a39cb", "brave", "opera", "thorium", "waterfox", "librewolf", "floorp", "zen", "arc", "whale",
];

pub fn is_browser(aumid: &str) -> bool {
    !is_music_app(aumid) && aumid.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|word| BROWSERS.iter().any(|b| word.starts_with(b)))
}

/// Icons a browser sends are no wider than this; the pictures pages give are larger.
const ICON_PX: u32 = 128;

/// A page without a picture of its own makes the browser send its logo or the site's icon, which filled the tile as a
/// cropped cut-out (build 253, Richard). Those are small and square, or see-through around the shape; a cover is neither.
fn is_logo(bytes: &[u8]) -> bool {
    if image_mime(bytes) != Some("image/png") {
        return false;
    }
    let Ok(img) = image::load_from_memory_with_format(bytes, image::ImageFormat::Png) else { return false };
    let (w, h) = (img.width(), img.height());
    if w == h && w <= ICON_PX {
        return true;
    }
    let clear = img.to_rgba8().pixels().filter(|p| p[3] < 128).count();
    clear * 20 >= (w * h) as usize
}

/// Image type from the first bytes: players often leave the stream's content type empty or wrong.
pub fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        [b'B', b'M', ..] => Some("image/bmp"),
        _ => None,
    }
}

struct Cover {
    source: String,
    key: String,
    data: Option<String>,
    /// Re-read until this instant even when `data` is set (title often precedes the cover).
    refresh_until: Instant,
    /// Still nothing after this: ask only every `SLOW_POLL`.
    retry_until: Instant,
    asked_at: Instant,
    /// Previous track's cover, shown until the new one arrives or the hold expires.
    carried: Option<(String, Instant)>,
}

struct HeldMetadata {
    source: String,
    title: String,
    artist: String,
    album: String,
    at: Instant,
}

#[derive(Default)]
struct Poller {
    cover: Option<Cover>,
    held: Option<HeldMetadata>,
    /// The last snapshot showed a media session.
    session: bool,
    /// When Liner's windows were last looked for, and whether there was one.
    windows_at: Option<Instant>,
    liner_running: bool,
    pids: liner::KnownPids,
    windowed: Option<MediaState>,
    quiet: HashMap<String, Instant>,
    /// Something played, or this began.
    played: Option<Instant>,
    /// The last look put a session to rest: what it shows changed with no event to announce it.
    turned: bool,
}

impl Poller {
    /// A running Liner that exposes no media session at all: show what its window title says.
    fn window_only_state(&mut self) -> MediaState {
        // Enumerating windows at every look for players that are not running would be wasteful.
        let every = if self.liner_running { LINER_POLL } else { SLOW_POLL };
        if self.windows_at.is_none_or(|t| t.elapsed() >= every) {
            self.windows_at = Some(Instant::now());
            let windows = liner::windows_known(&mut self.pids);
            self.liner_running = !windows.is_empty();
            self.windowed = liner::window_metadata(&windows).filter(|(_, artist)| !artist.is_empty()).map(|(title, artist)| MediaState {
                available: true,
                title,
                artist,
                status: Status::Unknown.name().to_string(),
                source_app: "Liner.exe".into(),
                is_liner: true,
                can_next: true,
                can_previous: true,
                ..Default::default()
            });
        }
        self.windowed.clone().unwrap_or_default()
    }

    /// The player announced new properties: its cover may follow (many publish the title first). Not while the outgoing
    /// cover is still carried: a longer wait would outlast it.
    fn properties_changed(&mut self) {
        if let Some(cover) = self.cover.as_mut().filter(|c| c.carried.is_none()) {
            let now = Instant::now();
            cover.refresh_until = now + COVER_REFRESH;
            cover.retry_until = now + COVER_RETRY;
        }
    }

    /// The cover may still change without anything else happening.
    fn cover_settling(&self) -> bool {
        let now = Instant::now();
        self.cover.as_ref().is_some_and(|c| {
            now < c.refresh_until || (c.data.is_none() && now < c.retry_until) || c.carried.as_ref().is_some_and(|(_, until)| *until > now)
        })
    }

    fn cover_for(&mut self, session: &GlobalSystemMediaTransportControlsSession, state: &MediaState) -> Option<String> {
        let now = Instant::now();
        let key = format!("{}|{}|{}|{}", state.source_app, state.title, state.artist, state.album);
        let same_track = self.cover.as_ref().is_some_and(|c| c.key == key);
        if !same_track {
            let previous = self.cover.take();
            // Crossfade: keep the outgoing cover on screen until the incoming one is published.
            let carried = previous
                .filter(|p| state.is_liner && p.source == state.source_app)
                .and_then(|p| p.data.or(p.carried.filter(|(_, until)| *until > now).map(|(data, _)| data)))
                .map(|data| (data, now + CROSSFADE_HOLD));
            self.cover = Some(Cover { source: state.source_app.clone(), key, data: None, refresh_until: now + COVER_REFRESH, retry_until: now + COVER_RETRY, asked_at: now, carried });
        }
        let cover = self.cover.as_mut()?;
        let missing = cover.data.is_none() && (now < cover.retry_until || now.duration_since(cover.asked_at) >= SLOW_POLL);
        if missing || now < cover.refresh_until {
            cover.asked_at = now;
            if let Some(fresh) = read_thumbnail(session, is_browser(&state.source_app)) {
                // A cover identical to the carried one is the outgoing track's: not "arrived" yet.
                let stale = cover.carried.as_ref().is_some_and(|(old, _)| *old == fresh) && now < cover.refresh_until;
                if !stale {
                    cover.data = Some(fresh);
                    cover.carried = None;
                }
            }
        }
        cover.data.clone().or_else(|| cover.carried.as_ref().filter(|(_, until)| *until > now).map(|(data, _)| data.clone()))
    }

    /// Before the look: which sessions rest now.
    fn look_for_rest(&mut self, manager: &GlobalSystemMediaTransportControlsSessionManager, limit: Option<Duration>) {
        let sessions: Vec<(String, Status)> = list_sessions(manager).unwrap_or_default().iter().map(|s| (session_aumid(s), session_status(s))).collect();
        let now = Instant::now();
        if self.played.is_none() || sessions.iter().any(|(_, s)| *s == Status::Playing) {
            self.played = Some(now);
        }
        let rested = Some(rest(&mut self.quiet, &sessions, now, limit));
        let mut last = RESTED.lock();
        self.turned = *last != rested;
        *last = rested;
    }

    /// Whether the tile steps aside for what the look found.
    fn rests(&self, state: &MediaState, limit: Option<Duration>) -> bool {
        if self.session {
            return state.status != Status::Playing.name() && RESTED.lock().as_ref().is_some_and(|r| r.contains(&state.source_app));
        }
        !state.available && !self.liner_running && limit.is_some_and(|l| self.played.is_some_and(|t| t.elapsed() >= l))
    }

    fn snapshot(&mut self, manager: &GlobalSystemMediaTransportControlsSessionManager) -> MediaState {
        let Some((session, aumid)) = choose_session(manager) else {
            self.cover = None;
            self.session = false;
            return self.window_only_state();
        };
        self.session = true;
        self.windows_at = None;
        self.windowed = None;

        let mut state = MediaState { available: true, is_liner: liner::is_liner_aumid(&aumid), source_app: aumid, ..Default::default() };
        if let Ok(props) = session.TryGetMediaPropertiesAsync().and_then(|op| op.join()) {
            state.title = props.Title().map(|s| s.to_string()).unwrap_or_default();
            state.artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
            state.album = props.AlbumTitle().map(|s| s.to_string()).unwrap_or_default();
        }
        if let Ok(info) = session.GetPlaybackInfo() {
            if let Ok(status) = info.PlaybackStatus() {
                state.status = Status::from_winrt(status).name().to_string();
            }
            if let Ok(controls) = info.Controls() {
                state.can_next = controls.IsNextEnabled().unwrap_or(false);
                state.can_previous = controls.IsPreviousEnabled().unwrap_or(false);
                state.can_seek = controls.IsPlaybackPositionEnabled().unwrap_or(false);
            }
        }
        if let Ok(timeline) = session.GetTimelineProperties() {
            let start = timeline.StartTime().map(|t| t.Duration).unwrap_or(0);
            let end = timeline.EndTime().map(|t| t.Duration).unwrap_or(0);
            let position = timeline.Position().map(|t| t.Duration).unwrap_or(0);
            state.duration_ms = ((end - start) / 10_000).max(0);
            state.position_ms = ((position - start) / 10_000).clamp(0, state.duration_ms);
            state.position_at = timeline.LastUpdatedTime().map(|t| unix_ms(t.UniversalTime)).unwrap_or(0);
        }
        state.can_seek &= state.duration_ms > 0;

        if state.is_liner {
            // Media keys reach Liner even when its session does not advertise the controls.
            state.can_next = true;
            state.can_previous = true;
            if state.title.trim().is_empty() {
                let now = Instant::now();
                let held = self
                    .held
                    .as_ref()
                    .filter(|h| h.source == state.source_app && now.duration_since(h.at) < CROSSFADE_HOLD)
                    .map(|h| (h.title.as_str(), h.artist.as_str(), h.album.as_str()));
                let window = liner::window_metadata(&liner::windows_known(&mut self.pids));
                let (title, artist, album) = resolve_metadata((&state.title, &state.artist, &state.album), window, held);
                state.title = title;
                state.artist = artist;
                state.album = album;
            } else {
                self.held = Some(HeldMetadata {
                    source: state.source_app.clone(),
                    title: state.title.clone(),
                    artist: state.artist.clone(),
                    album: state.album.clone(),
                    at: Instant::now(),
                });
            }
        }

        state.thumbnail = self.cover_for(&session, &state);
        state
    }
}

/// WinRT `DateTime` (100 ns ticks since 1601) -> Unix milliseconds.
fn unix_ms(universal_time: i64) -> i64 {
    (universal_time - 116_444_736_000_000_000) / 10_000
}

/// Seek bar click: move the presented session to `position_ms`.
pub fn seek(position_ms: i64) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.join()).map_err(|e| e.to_string())?;
    let (session, _) = choose_session(&manager).ok_or("nothing is playing")?;
    let start = session.GetTimelineProperties().and_then(|t| t.StartTime()).map(|t| t.Duration).unwrap_or(0);
    let accepted = session
        .TryChangePlaybackPositionAsync(start + position_ms.max(0) * 10_000)
        .and_then(|op| op.join())
        .map_err(|e| e.to_string())?;
    if !accepted {
        return Err("the media app does not support seeking".into());
    }
    // The seek bar holds the clicked place for 2.5 s only: a player that announces no timeline change must not wait
    // for the slow poll.
    if let Some(sender) = SENDER.get() {
        let _ = sender.lock().send(Message::Changed(Change::Seek));
    }
    Ok(())
}

fn execute(manager: &GlobalSystemMediaTransportControlsSessionManager, command: MediaCommand) -> Result<(), String> {
    let Some((session, aumid)) = choose_session(manager) else {
        // No session: a running Liner still answers hardware media keys.
        if liner::windows().is_empty() {
            return Err("nothing is playing".into());
        }
        return send_media_key(media_key_for(command));
    };
    let is_liner = liner::is_liner_aumid(&aumid);
    let controls = session.GetPlaybackInfo().and_then(|info| info.Controls()).ok();
    let capable = controls
        .as_ref()
        .and_then(|c| match command {
            MediaCommand::TogglePlayPause => c.IsPlayPauseToggleEnabled(),
            MediaCommand::Pause => c.IsPauseEnabled(),
            MediaCommand::Play => c.IsPlayEnabled(),
            MediaCommand::Next => c.IsNextEnabled(),
            MediaCommand::Previous => c.IsPreviousEnabled(),
        }
        .ok())
        .unwrap_or(true);

    let before = if is_liner { observe(&session) } else { Observed::default() };
    // A capability reported as false is still attempted for other players (their flags are often
    // wrong); for Liner the media key is the more reliable path, so skip straight to it.
    let attempt = !is_liner || capable;
    let accepted = attempt
        && match command {
            MediaCommand::TogglePlayPause => session.TryTogglePlayPauseAsync(),
            MediaCommand::Pause => session.TryPauseAsync(),
            MediaCommand::Play => session.TryPlayAsync(),
            MediaCommand::Next => session.TrySkipNextAsync(),
            MediaCommand::Previous => session.TrySkipPreviousAsync(),
        }
        .and_then(|op| op.join())
        .unwrap_or(false);

    if !is_liner {
        return if accepted { Ok(()) } else { Err("the media app rejected the command".into()) };
    }

    let mut after = before.clone();
    let mut acked = false;
    if accepted {
        let deadline = Instant::now() + ACK_TIMEOUT;
        loop {
            after = observe(&session);
            acked = acknowledged(command, &before, &after);
            if acked || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(ACK_POLL);
        }
    }
    if needs_media_key(command, capable, accepted, acked, after.status) {
        send_media_key(media_key_for(command))?;
    }
    Ok(())
}

fn run(app: AppHandle, tx: Sender<Message>, rx: Receiver<Message>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut manager: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
    let mut last_sent: Option<MediaState> = None;
    let mut poller = Poller::default();
    let mut manager_events: Option<ManagerEvents> = None;
    let mut session_events: Vec<SessionEvents> = Vec::new();
    // The app ids `session_events` belong to, and whether Windows said they changed.
    let mut watched: Vec<String> = Vec::new();
    let mut rewatch = true;
    let mut missed = 0u8;
    let mut command_at: Option<Instant> = None;
    let mut last = Instant::now();
    let mut wait = FAST_POLL;
    loop {
        if manager.is_none() {
            manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.join()).ok();
            manager_events = manager.as_ref().and_then(|m| ManagerEvents::new(m, &tx));
            rewatch = true;
        }
        let mut due = last + wait;
        let mut announced = false;
        loop {
            match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(Message::Request(request)) => {
                    let result = match &manager {
                        Some(m) => execute(m, request.command),
                        None => Err("media service unavailable".into()),
                    };
                    let _ = request.reply.send(result);
                    command_at = Some(Instant::now());
                    announced = true;
                    break;
                }
                Ok(Message::Changed(change)) => {
                    announced = true;
                    match change {
                        Change::Sessions => rewatch = true,
                        Change::Properties => poller.properties_changed(),
                        Change::Seek => command_at = Some(Instant::now()),
                        Change::Other => {}
                    }
                    due = due_after_change(Instant::now(), last, due);
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        let had_session = poller.session;
        let mut dead = false;
        let state = match &manager {
            Some(m) => {
                // Registered before the read, so nothing that changes in between is lost.
                match list_sessions(m) {
                    Ok(list) => {
                        let ids: Vec<String> = list.iter().map(session_aumid).collect();
                        if rewatch || ids != watched {
                            session_events = list.into_iter().map(|s| SessionEvents::new(s, &tx)).collect();
                            watched = ids;
                            rewatch = false;
                        }
                    }
                    Err(_) => dead = true,
                }
                // The setting as minutes; 0: the tile always stays.
                let limit = app.try_state::<crate::AppState>().map(|s| s.settings.read().music_hide_minutes).filter(|m| *m > 0).map(|m| Duration::from_secs(u64::from(m) * 60));
                poller.look_for_rest(m, limit);
                let mut state = poller.snapshot(m);
                state.resting = poller.rests(&state, limit);
                state
            }
            None => MediaState::default(),
        };
        // Nobody can promise that every player's events arrive: a change only the slow poll found counts against them.
        let slow = wait >= SLOW_POLL && !announced && !poller.turned;
        let same = |l: &MediaState| (&l.source_app, &l.status, &l.title, &l.artist) == (&state.source_app, &state.status, &state.title, &state.artist);
        if slow && missed < MISSED_LIMIT && (had_session || poller.session) && last_sent.as_ref().is_some_and(|l| !same(l)) {
            missed += 1;
            if missed == MISSED_LIMIT {
                super::exit_log(&format!("media: change events were missed ({}), back to a look every second", state.source_app));
            }
        }
        // Until the current session is among the watched ones its events are not ours.
        let events = missed < MISSED_LIMIT
            && !dead
            && manager_events.is_some()
            && session_events.iter().all(SessionEvents::complete)
            && (!poller.session || !session_events.is_empty());
        wait = poll_every(Look {
            session: poller.session.then_some(state.status.as_str()),
            is_liner: state.is_liner,
            liner_running: poller.liner_running,
            settling: poller.cover_settling() || command_at.is_some_and(|t| t.elapsed() < COVER_REFRESH),
            events,
            away: presence::away(),
        });
        if dead {
            // The media service restarted: ask for a new manager before the next look.
            session_events.clear();
            watched.clear();
            manager_events = None;
            manager = None;
        }
        last = Instant::now();
        if last_sent.as_ref() != Some(&state) {
            if let Some(latest) = LATEST.get() {
                *latest.lock() = state.clone();
            }
            let mut state = state;
            // An unchanged cover (a data URL, often 50-300 KB) stays out of the event: every timeline or play / pause
            // update re-sent it to each webview, which parsed it on its main thread. `coverKept`: keep the one you have.
            let cover_kept = state.thumbnail.is_some() && last_sent.as_ref().is_some_and(|l| l.thumbnail == state.thumbnail);
            let cover = if cover_kept { state.thumbnail.take() } else { None };
            let _ = app.emit("media:state", MediaEvent { state: &state, cover_kept });
            state.thumbnail = state.thumbnail.take().or(cover);
            last_sent = Some(state);
        }
    }
}

/// `media:state` payload: the state, its cover left out when `cover_kept`.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct MediaEvent<'a> {
    #[serde(flatten)]
    state: &'a MediaState,
    cover_kept: bool,
}

pub fn start(app: AppHandle) {
    let (tx, rx) = mpsc::channel::<Message>();
    let _ = SENDER.set(parking_lot::Mutex::new(tx.clone()));
    let _ = LATEST.set(parking_lot::Mutex::new(MediaState::default()));
    std::thread::Builder::new()
        .name("lucent-media".into())
        .spawn(move || run(app, tx, rx))
        .expect("spawn media thread");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_type_comes_from_its_bytes() {
        assert_eq!(image_mime(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A]), Some("image/png"));
        assert_eq!(image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(image_mime(b"RIFF\x10\x00\x00\x00WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_mime(b"GIF89a"), Some("image/gif"));
        assert_eq!(image_mime(b"<svg"), None);
        assert_eq!(image_mime(&[]), None);
    }

    #[test]
    fn a_kept_cover_stays_out_of_the_media_event() {
        let state = MediaState { available: true, title: "Song".into(), ..Default::default() };
        let json = serde_json::to_value(MediaEvent { state: &state, cover_kept: true }).unwrap();
        assert_eq!(json["coverKept"], true);
        assert_eq!(json["title"], "Song");
        assert!(json["thumbnail"].is_null());
    }

    #[test]
    fn events_allow_the_slow_poll_and_liner_keeps_its_rate() {
        let playing = Look { session: Some("Playing"), events: true, ..Default::default() };
        assert_eq!(poll_every(playing), SLOW_POLL);
        assert_eq!(poll_every(Look { settling: true, ..playing }), FAST_POLL);
        assert_eq!(poll_every(Look { events: false, ..playing }), FAST_POLL);
        assert_eq!(poll_every(Look { is_liner: true, ..playing }), FAST_POLL);
        // Away changes nothing while something plays; a paused player can wait.
        assert_eq!(poll_every(Look { is_liner: true, away: true, ..playing }), FAST_POLL);
        assert_eq!(poll_every(Look { session: Some("Paused"), is_liner: true, away: true, ..playing }), SLOW_POLL);
        assert_eq!(poll_every(Look { session: Some("Paused"), away: true, events: false, ..playing }), FAST_POLL);
        // No session: Liner may still show in its window title.
        let none = Look { events: true, ..Default::default() };
        assert_eq!(poll_every(none), SLOW_POLL);
        assert_eq!(poll_every(Look { liner_running: true, away: true, ..none }), LINER_POLL);
        assert_eq!(poll_every(Look { events: false, ..none }), FAST_POLL);
    }

    #[test]
    fn a_change_event_looks_soon_but_never_faster_than_once_a_second() {
        let last = Instant::now();
        let due = last + SLOW_POLL;
        let at = |ms: u64| last + Duration::from_millis(ms);
        // Long after the last look: once the burst is in, and later events of the burst do not push it back.
        assert_eq!(due_after_change(at(5_000), last, due), at(5_300));
        assert_eq!(due_after_change(at(5_100), last, at(5_300)), at(5_300));
        // Right after the last look.
        assert_eq!(due_after_change(at(100), last, due), at(1_000));
        assert_eq!(due_after_change(at(950), last, at(1_000)), at(1_000));
    }

    #[test]
    fn a_browsers_logo_is_not_a_cover() {
        let png = |w: u32, h: u32, clear: fn(u32, u32) -> bool| {
            let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([200, 30, 30, if clear(x, y) { 0 } else { 255 }]));
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        // A see-through logo of any size, and a small solid site icon.
        assert!(is_logo(&png(256, 256, |x, y| x < 40 || y < 40)));
        assert!(is_logo(&png(64, 64, |_, _| false)));
        // A video still, a square cover, and one with only its corners rounded off.
        assert!(!is_logo(&png(320, 180, |_, _| false)));
        assert!(!is_logo(&png(300, 300, |_, _| false)));
        assert!(!is_logo(&png(300, 300, |x, y| x + y < 12)));
        assert!(!is_logo(&[0xFF, 0xD8, 0xFF, 0xE0]));

        for id in ["Vivaldi.IPYFNCZ6UM", "Chrome", "MSEdge", "308046B0AF4A39CB", "Chrome._crx_abcdefghijklmnop"] {
            assert!(is_browser(id), "{id}");
        }
        for id in ["Spotify.exe", "Liner.exe", "Chrome._crx_cinhimbnkkaeohfgghhklpknlkffjgod", "VideoLAN.VLC"] {
            assert!(!is_browser(id), "{id}");
        }
    }

    fn cand(aumid: &str, status: Status, is_current: bool) -> Candidate {
        Candidate { aumid: aumid.into(), status, is_current, rested: false }
    }

    #[test]
    fn a_music_app_is_told_from_a_browser() {
        for id in [
            "Spotify.exe",
            "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify",
            "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App",
            "com.squirrel.TIDAL.TIDAL",
            "cloudmusic.exe",
            "Liner.exe",
            "Chrome._crx_cinhimbnkkaeohfgghhklpknlkffjgod",
            "music.youtube.com-5929E5C0_8wekyb3d8bbwe!App",
        ] {
            assert!(is_music_app(id), "{id}");
        }
        for id in ["Chrome", "MSEdge", "Vivaldi.exe", "308046B0AF4A39CB", "vlc.exe", "www.youtube.com-54E21B02_pd8mbgmqs65xy!App", "Cartoon.exe", ""] {
            assert!(!is_music_app(id), "{id}");
        }
    }

    #[test]
    fn a_paused_video_rests_after_a_while_and_a_music_app_never() {
        let t0 = Instant::now();
        let at = |min: u64| t0 + Duration::from_secs(min * 60);
        let five = Some(Duration::from_secs(300));
        let (video, music) = ("Chrome".to_string(), "Spotify.exe".to_string());
        let open = |v: Status| [(video.clone(), v), (music.clone(), Status::Paused)];
        let mut quiet = HashMap::new();
        assert!(rest(&mut quiet, &open(Status::Paused), at(0), five).is_empty());
        assert!(rest(&mut quiet, &open(Status::Paused), at(4), five).is_empty());
        assert_eq!(rest(&mut quiet, &open(Status::Paused), at(5), five), HashSet::from([video.clone()]));
        assert!(rest(&mut quiet, &open(Status::Paused), at(60), None).is_empty(), "set to never");
        // Played again: the time starts over.
        assert!(rest(&mut quiet, &open(Status::Playing), at(61), five).is_empty());
        assert!(rest(&mut quiet, &open(Status::Paused), at(62), five).is_empty());
        assert!(rest(&mut quiet, &open(Status::Paused), at(66), five).is_empty());
        assert!(!rest(&mut quiet, &open(Status::Paused), at(67), five).is_empty());
        // Closed: nothing is kept about it.
        assert!(rest(&mut quiet, &[], at(68), five).is_empty() && quiet.is_empty());
    }

    #[test]
    fn a_video_at_rest_gives_way_to_a_paused_music_app() {
        let mut sessions = [cand("Chrome", Status::Paused, true), cand("Spotify.exe", Status::Paused, false)];
        assert_eq!(pick_session(&sessions), Some(0), "just paused: still the one to go on with");
        sessions[0].rested = true;
        assert_eq!(pick_session(&sessions), Some(1));
        assert_eq!(pick_session(&sessions[..1]), Some(0));
    }

    #[test]
    fn playing_liner_beats_the_current_browser_tab() {
        let sessions = [cand("chrome.exe", Status::Playing, true), cand("Spotify.exe", Status::Playing, false), cand("Liner.exe", Status::Playing, false)];
        assert_eq!(pick_session(&sessions), Some(2));
    }

    #[test]
    fn paused_liner_beats_other_playing_players() {
        let sessions = [cand("MSEdge", Status::Playing, true), cand("com.liner.desktop", Status::Paused, false)];
        assert_eq!(pick_session(&sessions), Some(1));
    }

    #[test]
    fn playing_liner_beats_paused_liner() {
        let sessions = [cand("Liner", Status::Paused, true), cand("LINER.EXE", Status::Playing, false)];
        assert_eq!(pick_session(&sessions), Some(1));
    }

    #[test]
    fn stopped_liner_yields_to_active_players() {
        let sessions = [cand("Liner.exe", Status::Stopped, false), cand("Spotify.exe", Status::Paused, false), cand("vlc.exe", Status::Playing, false)];
        assert_eq!(pick_session(&sessions), Some(2));
        assert_eq!(pick_session(&sessions[..2]), Some(1));
        assert_eq!(pick_session(&sessions[..1]), Some(0));
    }

    #[test]
    fn without_liner_the_current_session_wins_ties() {
        let sessions = [cand("chrome.exe", Status::Playing, false), cand("Spotify.exe", Status::Playing, true)];
        assert_eq!(pick_session(&sessions), Some(1));
        let paused_current = [cand("chrome.exe", Status::Playing, false), cand("Spotify.exe", Status::Paused, true)];
        assert_eq!(pick_session(&paused_current), Some(0));
    }

    #[test]
    fn winrt_time_converts_to_unix_ms() {
        // 2026-01-01T00:00:00Z
        assert_eq!(unix_ms(134_116_992_000_000_000), 1_767_225_600_000);
    }

    #[test]
    fn no_sessions_picks_nothing() {
        assert_eq!(pick_session(&[]), None);
    }

    #[test]
    fn rank_order_is_liner_playing_liner_paused_then_others() {
        let ranks = [
            session_rank("Liner.exe", Status::Playing),
            session_rank("Liner.exe", Status::Paused),
            session_rank("Spotify.exe", Status::Playing),
            session_rank("Spotify.exe", Status::Paused),
            session_rank("Liner.exe", Status::Changing),
            session_rank("Spotify.exe", Status::Closed),
        ];
        assert!(ranks.windows(2).all(|pair| pair[0] < pair[1]), "{ranks:?}");
    }

    fn obs(status: Status, track: &str, position: i64) -> Observed {
        Observed { status, track: track.into(), position, updated: position }
    }

    #[test]
    fn acknowledgement_tracks_the_requested_state() {
        let playing = obs(Status::Playing, "a|b", 10);
        let paused = obs(Status::Paused, "a|b", 10);
        assert!(acknowledged(MediaCommand::Pause, &playing, &paused));
        assert!(!acknowledged(MediaCommand::Pause, &playing, &playing));
        assert!(acknowledged(MediaCommand::Play, &paused, &playing));
        assert!(!acknowledged(MediaCommand::Play, &paused, &paused));
        assert!(acknowledged(MediaCommand::TogglePlayPause, &playing, &paused));
        assert!(!acknowledged(MediaCommand::TogglePlayPause, &paused, &paused));
        assert!(acknowledged(MediaCommand::Next, &playing, &obs(Status::Playing, "c|d", 10)));
        assert!(acknowledged(MediaCommand::Previous, &playing, &obs(Status::Playing, "a|b", 0)));
        assert!(!acknowledged(MediaCommand::Next, &playing, &playing));
    }

    #[test]
    fn media_key_fallback_fires_only_when_unacknowledged() {
        use MediaCommand::*;
        // Acknowledged by the renderer: never double-fire.
        for command in [TogglePlayPause, Pause, Play, Next, Previous] {
            assert!(!needs_media_key(command, true, true, true, Status::Playing));
        }
        // Accepted but ignored for 250 ms.
        assert!(needs_media_key(Pause, true, true, false, Status::Playing));
        assert!(needs_media_key(Next, true, true, false, Status::Playing));
        assert!(needs_media_key(TogglePlayPause, true, true, false, Status::Paused));
        // Capability false / rejected.
        assert!(needs_media_key(Previous, false, false, false, Status::Playing));
        assert!(needs_media_key(Play, true, false, false, Status::Paused));
        // The play/pause key toggles: never send it when already in the requested state.
        assert!(!needs_media_key(Pause, false, false, false, Status::Paused));
        assert!(!needs_media_key(Play, false, false, false, Status::Playing));
    }

    #[test]
    fn media_keys_map_to_commands() {
        assert_eq!(media_key_for(MediaCommand::TogglePlayPause), VK_MEDIA_PLAY_PAUSE);
        assert_eq!(media_key_for(MediaCommand::Pause), VK_MEDIA_PLAY_PAUSE);
        assert_eq!(media_key_for(MediaCommand::Play), VK_MEDIA_PLAY_PAUSE);
        assert_eq!(media_key_for(MediaCommand::Next), VK_MEDIA_NEXT_TRACK);
        assert_eq!(media_key_for(MediaCommand::Previous), VK_MEDIA_PREV_TRACK);
    }

    #[test]
    fn crossfade_metadata_falls_back_to_window_then_held() {
        let own = resolve_metadata(("Song", "Artist", "Album"), Some(("X".into(), "Y".into())), Some(("H", "I", "J")));
        assert_eq!(own, ("Song".into(), "Artist".into(), "Album".into()));

        let window = resolve_metadata(("", "", ""), Some(("Midnight City".into(), "M83".into())), Some(("H", "I", "J")));
        assert_eq!(window, ("Midnight City".into(), "M83".into(), String::new()));

        let window_no_artist = resolve_metadata(("  ", "Session Artist", ""), Some(("Intro".into(), String::new())), None);
        assert_eq!(window_no_artist, ("Intro".into(), "Session Artist".into(), String::new()));

        let held = resolve_metadata(("", "", ""), None, Some(("Held", "Artist", "Album")));
        assert_eq!(held, ("Held".into(), "Artist".into(), "Album".into()));

        let nothing = resolve_metadata(("", "", ""), None, None);
        assert_eq!(nothing.0, "");
    }
}
