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
    /// The default microphone is muted (Windows' own mute, the one Lucent's mic button flips).
    pub muted: bool,
}

/// The call app a consent-store label belongs to, by its executable / package name.
pub fn call_app(label: &str) -> Option<&'static str> {
    let l = label.to_ascii_lowercase();
    let is = |names: &[&str]| names.iter().any(|n| l == *n || l.starts_with(n));
    if is(&["ms-teams", "msteams", "teams"]) {
        Some("Teams")
    } else if is(&["zoom", "cpthost"]) {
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
        Some((app, since)) => CallState { active: true, app: Some(app.to_string()), since_ms: Some(since), camera, recording, muted },
        None => CallState { recording, muted, ..Default::default() },
    }
}

/// Consent-store label: the packaged family's app name, or the executable of a `NonPackaged` path.
fn label(key: &str, packaged: bool) -> String {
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

pub fn state() -> CallState {
    let muted = super::microphone::state().muted;
    call_from(&holders("microphone"), &holders("webcam"), muted)
}

static LAST: parking_lot::Mutex<Option<CallState>> = parking_lot::Mutex::new(None);

/// The last state the watcher saw (the Now slot's first read).
pub fn current() -> CallState {
    LAST.lock().clone().unwrap_or_else(state)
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
            loop {
                let _ = RegNotifyChangeKeyValue(mic, true, filter, Some(mic_event), true);
                let _ = RegNotifyChangeKeyValue(cam, true, filter, Some(cam_event), true);
                let now = state();
                let (changed, call_flip) = {
                    let mut last = LAST.lock();
                    let was_active = last.as_ref().is_some_and(|s| s.active);
                    let changed = last.as_ref() != Some(&now);
                    *last = Some(now.clone());
                    (changed, was_active != now.active)
                };
                if changed {
                    let _ = app.emit("call:state", &now);
                }
                if call_flip {
                    crate::commands::on_call_changed(&app, now.active);
                }
                let woke = WaitForMultipleObjects(&[mic_event, cam_event], false, 60_000);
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
    fn apps_are_named_from_executables_and_packages() {
        assert_eq!(call_app("Zoom"), Some("Zoom"));
        assert_eq!(call_app("MSTeams"), Some("Teams"));
        assert_eq!(call_app("vivaldi"), Some("Browser"));
        assert_eq!(call_app("Spotify"), None);
        assert_eq!(label("C:#Program Files#Zoom#bin#Zoom.exe", false), "Zoom");
        assert_eq!(label("MSTeams_8wekyb3d8bbwe", true), "MSTeams");
    }
}
