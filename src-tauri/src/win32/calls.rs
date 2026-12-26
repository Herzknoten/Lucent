//! Meeting mode (Richard, 2026-12-09): is a call on, in which app, since when, with the camera, and is Granola
//! recording. Read from the consent store Windows' own privacy indicator reads (`CapabilityAccessManager\ConsentStore`,
//! microphone and webcam): an app holds the device while `LastUsedTimeStop` is 0, and `LastUsedTimeStart` says since
//! when. No polling: a watcher thread sleeps on registry change notifications for both keys and emits `call:state`
//! only when the answer changes.

use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME, RRF_RT_REG_QWORD,
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects};
use windows::core::{PCWSTR, PWSTR};

use super::{from_wide, wide};

const STORE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore";
/// FILETIME (100 ns since 1601) of the Unix epoch.
const EPOCH_FILETIME: u64 = 116_444_736_000_000_000;

/// One app holding a device: its consent-store label and since when (Unix ms).
#[derive(Debug, Clone, PartialEq)]
pub struct Holder {
    pub app: String,
    pub since_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallState {
    /// A call app has the microphone.
    pub active: bool,
    /// "Teams", "Zoom", "Browser" (Meet and the like), …
    pub app: Option<String>,
    /// When the call app took the microphone (Unix ms).
    pub since_ms: Option<i64>,
    /// A call app has the camera too.
    pub camera: bool,
    /// Granola holds the microphone: it is recording.
    pub recording: bool,
    /// The default microphone is muted (Windows' own mute, the one Herzbar's mic button flips).
    pub muted: bool,
    /// During a Zoom call: Zoom's own mute, read from its Mute/Unmute button (build 118). None: not found.
    pub zoom_muted: Option<bool>,
    /// During a Zoom call: Zoom's camera is on (its Start/Stop Video button).
    pub zoom_video: Option<bool>,
}

/// The call app a consent-store label belongs to, by its executable / package name.
pub fn call_app(label: &str) -> Option<&'static str> {
    let l = label.to_ascii_lowercase();
    let is = |names: &[&str]| names.iter().any(|n| l == *n || l.starts_with(n));
    if is(&["ms-teams", "msteams", "teams"]) {
        Some("Teams")
    } else if is(&["zoom", "cpthost", "aomhost"]) {
        Some("Zoom")
    } else if is(&["webex", "ciscocollabhost", "atmgr"]) {
        Some("Webex")
    } else if is(&["slack"]) {
        Some("Slack")
    } else if is(&["discord"]) {
        Some("Discord")
    } else if is(&["facetime", "skype", "whatsapp", "wechat", "weixin", "telegram", "signal"]) {
        Some("Call")
    } else if is(&["vivaldi", "chrome", "msedge", "firefox", "brave", "arc", "opera"]) {
        Some("Browser")
    } else {
        None
    }
}

/// The call state from who holds the microphone and the camera.
pub fn call_from(mic: &[Holder], cam: &[Holder], muted: bool) -> CallState {
    let recording = mic.iter().any(|h| h.app.to_ascii_lowercase().starts_with("granola"));
    let call = mic.iter().filter_map(|h| call_app(&h.app).map(|a| (a, h.since_ms))).min_by_key(|(_, since)| *since);
    let camera = cam.iter().any(|h| call_app(&h.app).is_some());
    match call {
        Some((app, since)) => CallState { active: true, app: Some(app.to_string()), since_ms: Some(since), camera, recording, muted, ..Default::default() },
        None => CallState { recording, muted, ..Default::default() },
    }
}

/// Consent-store label: the packaged family's app name, or the executable of a `NonPackaged` path.
pub(crate) fn label(key: &str, packaged: bool) -> String {
    if packaged {
        let family = key.split('_').next().unwrap_or(key);
        return family.rsplit('.').next().unwrap_or(family).to_string();
    }
    let file = key.rsplit(['#', '\\']).next().unwrap_or(key);
    let lower = file.to_ascii_lowercase();
    lower.strip_suffix(".exe").map(|s| file[..s.len()].to_string()).unwrap_or_else(|| file.to_string())
}

fn qword(key: HKEY, subkey: &[u16], value: &str) -> Option<u64> {
    let wvalue = wide(value);
    let mut data = 0u64;
    let mut size = 8u32;
    let err = unsafe {
        RegGetValueW(key, PCWSTR(subkey.as_ptr()), PCWSTR(wvalue.as_ptr()), RRF_RT_REG_QWORD, None, Some(&mut data as *mut u64 as *mut core::ffi::c_void), Some(&mut size))
    };
    err.is_ok().then_some(data)
}

fn scan(path: &str, packaged: bool, out: &mut Vec<Holder>) {
    let wpath = wide(path);
    let mut key = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(wpath.as_ptr()), None, KEY_READ, &mut key) }.is_err() {
        return;
    }
    let mut index = 0u32;
    loop {
        let mut name = [0u16; 512];
        let mut len = name.len() as u32;
        if unsafe { RegEnumKeyExW(key, index, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) }.is_err() {
            break;
        }
        index += 1;
        let sub = &name[..=len as usize];
        let raw = from_wide(&name[..len as usize]);
        if packaged && raw == "NonPackaged" {
            continue;
        }
        let start = qword(key, sub, "LastUsedTimeStart");
        if start.is_some_and(|s| s > 0) && qword(key, sub, "LastUsedTimeStop") == Some(0) {
            let since_ms = start.map(|s| (s.saturating_sub(EPOCH_FILETIME) / 10_000) as i64).unwrap_or(0);
            out.push(Holder { app: label(&raw, packaged), since_ms });
        }
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
}

fn holders(capability: &str) -> Vec<Holder> {
    let mut out = Vec::new();
    scan(&format!("{STORE}\\{capability}"), true, &mut out);
    scan(&format!("{STORE}\\{capability}\\NonPackaged"), false, &mut out);
    out
}

/// First time each app was seen capturing (Unix ms), for « since » on the WASAPI side, which has no history.
static SEEN: parking_lot::Mutex<Vec<(String, i64)>> = parking_lot::Mutex::new(Vec::new());

/// Apps streaming from any active capture endpoint right now (WASAPI sessions in the Active state), by executable.
/// The consent store stopped being written on Richard's Dell after 2026-10-21 (found 2026-12-13, Windows build
/// 26300), so meeting detection never fired there; this is the source that works, the consent store only adds to it.
pub fn capture_holders() -> Vec<Holder> {
    use windows::Win32::Media::Audio::{
        AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
        eCapture,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    use windows::core::Interface;
    let own = std::process::id();
    let mut labels: Vec<String> = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return Vec::new() };
        let Ok(devices) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else { return Vec::new() };
        for d in 0..devices.GetCount().unwrap_or(0) {
            let Ok(device) = devices.Item(d) else { continue };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(list) = manager.GetSessionEnumerator() else { continue };
            for i in 0..list.GetCount().unwrap_or(0) {
                let Ok(control) = list.GetSession(i) else { continue };
                if !matches!(control.GetState(), Ok(st) if st == AudioSessionStateActive) {
                    continue;
                }
                let Ok(control2) = control.cast::<IAudioSessionControl2>() else { continue };
                let pid = control2.GetProcessId().unwrap_or(0);
                if pid == 0 || pid == own {
                    continue;
                }
                if let Some(path) = super::apps_enum::process_image_path(pid) {
                    labels.push(label(&path.replace('\\', "#"), false));
                }
            }
        }
    }
    labels.sort();
    labels.dedup();
    stamp(labels, chrono::Utc::now().timestamp_millis())
}

fn stamp(labels: Vec<String>, now_ms: i64) -> Vec<Holder> {
    let mut seen = SEEN.lock();
    seen.retain(|(app, _)| labels.contains(app));
    labels
        .into_iter()
        .map(|app| {
            let since_ms = match seen.iter().find(|(a, _)| *a == app) {
                Some((_, t)) => *t,
                None => {
                    seen.push((app.clone(), now_ms));
                    now_ms
                }
            };
            Holder { app, since_ms }
        })
        .collect()
}

/// Both sources, one entry per app (the earlier « since » wins).
pub fn merge(mut a: Vec<Holder>, b: Vec<Holder>) -> Vec<Holder> {
    for h in b {
        match a.iter_mut().find(|x| x.app.eq_ignore_ascii_case(&h.app)) {
            Some(x) => x.since_ms = x.since_ms.min(h.since_ms),
            None => a.push(h),
        }
    }
    a
}

/// Who has the microphone now: live capture sessions plus whatever the consent store still reports.
pub fn mic_holders() -> Vec<Holder> {
    merge(capture_holders(), holders("microphone"))
}

/// Who has the camera now: Media Foundation's live report (`camera_watch`, build 151) plus whatever the consent store
/// still says (stale on the Dell since 2026-10-21, as for the microphone).
pub fn cam_holders() -> Vec<Holder> {
    let live = super::camera_watch::holders().into_iter().map(|(app, since_ms)| Holder { app, since_ms }).collect();
    merge(live, holders("webcam"))
}

/// Pure. Build 149 (Richard, 2026-12-14: « who is using my mic or camera »): the apps holding a device that Herzbar
/// has never seen hold one, with what they hold. `known` is every app seen before, any case.
pub fn newcomers(known: &[String], mic: &[Holder], cam: &[Holder]) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = Vec::new();
    let fresh = |app: &str| !known.iter().any(|k| k.eq_ignore_ascii_case(app));
    for h in mic.iter().filter(|h| fresh(&h.app)) {
        out.push((h.app.clone(), "microphone"));
    }
    for h in cam.iter().filter(|h| fresh(&h.app)) {
        match out.iter_mut().find(|(a, _)| a.eq_ignore_ascii_case(&h.app)) {
            Some(entry) => entry.1 = "microphone and camera",
            None => out.push((h.app.clone(), "camera")),
        }
    }
    out
}

const KNOWN_KEY: &str = "capture_known_apps";

/// One notice, once per app, the first time it takes the microphone or the camera; always a log line. The very
/// first run only learns what is open, so the apps he already uses then stay silent.
fn watch_newcomers(app: &AppHandle, mic: &[Holder], cam: &[Holder]) {
    use tauri::Manager;
    if mic.is_empty() && cam.is_empty() {
        return;
    }
    let db = &app.state::<crate::AppState>().db;
    let stored: Option<Vec<String>> = db.kv_get(KNOWN_KEY).and_then(|j| serde_json::from_str(&j).ok());
    let first_run = stored.is_none();
    let mut known = stored.unwrap_or_default();
    let new = newcomers(&known, mic, cam);
    if new.is_empty() {
        return;
    }
    for (name, what) in &new {
        known.push(name.clone());
        super::exit_log(&format!("capture: {name} uses the {what} for the first time{}", if first_run { " (first run, no notice)" } else { "" }));
        if !first_run {
            super::window_manager::push_toast(
                app,
                serde_json::json!({
                    "id": format!("capture-{}", name.to_ascii_lowercase()),
                    "kind": "system",
                    "title": format!("{name} is using your {what}"),
                    "subtitle": "First time Herzbar has seen this app use it. It will not ask again for this app.",
                }),
            );
        }
    }
    if let Ok(json) = serde_json::to_string(&known) {
        let _ = db.kv_set(KNOWN_KEY, &json);
    }
}

/// Only the default microphone's mute (`microphone::state()` would walk every holder again); false without one.
fn mic_muted() -> bool {
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eCommunications};
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    let read = || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let endpoint: IAudioEndpointVolume = enumerator.GetDefaultAudioEndpoint(eCapture, eCommunications)?.Activate(CLSCTX_ALL, None)?;
        endpoint.GetMute()
    };
    read().is_ok_and(|m| m.as_bool())
}

pub fn state() -> CallState {
    state_from(&mic_holders(), &cam_holders())
}

fn state_from(mic: &[Holder], cam: &[Holder]) -> CallState {
    let mut s = call_from(mic, cam, mic_muted());
    // Also while only meeting mode says Zoom (Zoom muted can let go of the microphone session).
    if (s.active && s.app.as_deref() == Some("Zoom")) || (!s.active && crate::meeting::state().app.as_deref() == Some("Zoom")) {
        let z = super::zoom_ctl::state();
        s.zoom_muted = z.muted;
        s.zoom_video = z.video;
    }
    s
}

static LAST: parking_lot::Mutex<Option<CallState>> = parking_lot::Mutex::new(None);

/// The last state the watcher saw (the Now slot's first read).
pub fn current() -> CallState {
    LAST.lock().clone().unwrap_or_else(state)
}

/// After Herzbar pressed a Zoom button: show the new state at once instead of on the watcher's next beat.
pub fn publish_zoom(app: &AppHandle, z: super::zoom_ctl::ZoomState) -> CallState {
    let mut s = current();
    s.zoom_muted = z.muted.or(s.zoom_muted);
    s.zoom_video = z.video.or(s.zoom_video);
    *LAST.lock() = Some(s.clone());
    let _ = app.emit("call:state", &s);
    s
}

/// The watcher: blocks on change notifications for the microphone and webcam stores (whole subtrees), re-reads, and
/// emits `call:state` when the answer changed. A 60 s timeout re-reads anyway (a missed notification, a mute flip).
pub fn start(app: AppHandle) {
    std::thread::Builder::new()
        .name("lucent-calls".into())
        .spawn(move || unsafe {
            let open = |cap: &str| {
                let path = wide(&format!("{STORE}\\{cap}"));
                let mut key = HKEY::default();
                RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), None, KEY_NOTIFY, &mut key).is_ok().then_some(key)
            };
            let (Some(mic), Some(cam)) = (open("microphone"), open("webcam")) else { return };
            let (Ok(mic_event), Ok(cam_event)) = (CreateEventW(None, false, false, PCWSTR::null()), CreateEventW(None, false, false, PCWSTR::null())) else {
                return;
            };
            let filter = REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_CHANGE_NAME;
            // A registration stays pending until it fires: re-arm only the key that fired (else they pile up).
            let (mut arm_mic, mut arm_cam) = (true, true);
            loop {
                if arm_mic {
                    let _ = RegNotifyChangeKeyValue(mic, true, filter, Some(mic_event), true);
                }
                if arm_cam {
                    let _ = RegNotifyChangeKeyValue(cam, true, filter, Some(cam_event), true);
                }
                // Read once per pass: each walk asks the audio service about every capture endpoint.
                let (on_mic, on_cam) = (mic_holders(), cam_holders());
                let now = state_from(&on_mic, &on_cam);
                let changed = {
                    let mut last = LAST.lock();
                    let changed = last.as_ref() != Some(&now);
                    *last = Some(now.clone());
                    changed
                };
                if changed {
                    let _ = app.emit("call:state", &now);
                }
                crate::meeting::observe(&app, &now);
                watch_newcomers(&app, &on_mic, &on_cam);
                // Build 119: the shared monitor's bars go private (Zoom only; one EnumWindows, no UI Automation).
                let shared = if now.active && now.app.as_deref() == Some("Zoom") { super::zoom_ctl::shared_monitor() } else { None };
                crate::commands::on_share(&app, shared);
                // WASAPI sessions have no cheap change notification across every endpoint: a 4 s re-read (a few COM
                // calls, well under a millisecond) is the safety net that actually sees calls on the Dell.
                let woke = WaitForMultipleObjects(&[mic_event, cam_event], false, 4_000);
                arm_mic = woke.0 == WAIT_OBJECT_0.0;
                arm_cam = woke.0 == WAIT_OBJECT_0.0 + 1;
                if woke.0 >= WAIT_OBJECT_0.0 + 2 && woke.0 != WAIT_TIMEOUT.0 {
                    // WAIT_FAILED: never spin.
                    std::thread::sleep(Duration::from_secs(5));
                }
                // A burst of writes (start + stop values) settles before the re-read.
                std::thread::sleep(Duration::from_millis(150));
            }
        })
        .expect("spawn calls watcher");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(app: &str, since_ms: i64) -> Holder {
        Holder { app: app.into(), since_ms }
    }

    #[test]
    fn a_call_app_on_the_microphone_is_a_call() {
        let s = call_from(&[h("ms-teams", 2_000), h("Granola", 1_000)], &[h("ms-teams", 2_500)], false);
        assert!(s.active && s.camera && s.recording);
        assert_eq!(s.app.as_deref(), Some("Teams"));
        assert_eq!(s.since_ms, Some(2_000));
    }

    #[test]
    fn a_recorder_or_dictation_alone_is_not_a_call() {
        let s = call_from(&[h("Granola", 1_000), h("WindowsSoundRecorder", 5)], &[], true);
        assert!(!s.active && s.recording && s.muted);
        assert_eq!(s.app, None);
    }

    #[test]
    fn only_an_app_never_seen_before_is_a_newcomer() {
        let known = vec!["zoom".to_string(), "Granola".to_string()];
        assert!(newcomers(&known, &[h("Zoom", 1), h("granola", 2)], &[h("Zoom", 1)]).is_empty());
        assert_eq!(newcomers(&known, &[h("Zoom", 1), h("obs64", 2)], &[]), vec![("obs64".to_string(), "microphone")]);
        assert_eq!(newcomers(&known, &[], &[h("Camera", 2)]), vec![("Camera".to_string(), "camera")]);
        assert_eq!(newcomers(&[], &[h("Discord", 1)], &[h("discord", 2)]), vec![("Discord".to_string(), "microphone and camera")]);
    }

    #[test]
    fn live_and_consent_holders_merge_by_app() {
        let m = merge(vec![h("Zoom", 5_000)], vec![h("zoom", 3_000), h("Granola", 4_000)]);
        assert_eq!(m, vec![h("Zoom", 3_000), h("Granola", 4_000)]);
    }

    #[test]
    fn live_holders_keep_their_first_seen_time() {
        let a = stamp(vec!["Zoom".into()], 1_000);
        let b = stamp(vec!["Zoom".into(), "Slack".into()], 9_000);
        assert_eq!(a, vec![h("Zoom", 1_000)]);
        assert_eq!(b, vec![h("Zoom", 1_000), h("Slack", 9_000)]);
        let c = stamp(vec![], 10_000);
        assert!(c.is_empty());
        assert_eq!(stamp(vec!["Zoom".into()], 11_000), vec![h("Zoom", 11_000)]);
    }

    #[test]
    fn apps_are_named_from_executables_and_packages() {
        assert_eq!(call_app("Zoom"), Some("Zoom"));
        assert_eq!(call_app("aomhost64"), Some("Zoom"));
        assert_eq!(call_app("CptHost"), Some("Zoom"));
        assert_eq!(call_app("LogiZoomBridge"), None);
        assert_eq!(call_app("MSTeams"), Some("Teams"));
        assert_eq!(call_app("vivaldi"), Some("Browser"));
        assert_eq!(call_app("Spotify"), None);
        assert_eq!(label("C:#Program Files#Zoom#bin#Zoom.exe", false), "Zoom");
        assert_eq!(label(&r"C:\Users\r\AppData\Local\Programs\Granola\Granola.exe".replace('\\', "#"), false), "Granola");
        assert_eq!(label("MSTeams_8wekyb3d8bbwe", true), "MSTeams");
    }
}
