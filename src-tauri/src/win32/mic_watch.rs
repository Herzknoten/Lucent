//! Who moves the microphone level (Richard's Dell, 2026-12-13: the default capture device was set to 75 % in the
//! morning and read 42 % that afternoon; earlier it sat at 4 % and Wispr Flow heard nothing). Every change to the
//! default recording device's level or mute is written to exit.log with the app in front and the change's context
//! GUID (Herzbar tags its own changes). Event-driven: Core Audio calls back, nothing polls; a drag is one line.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use parking_lot::Mutex;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
    MMDeviceEnumerator, eCapture, eConsole,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{GUID, PCWSTR, implement};

/// A burst (a slider drag, an app ramping its gain) settles into one line after this much quiet.
const SETTLE: Duration = Duration::from_millis(1500);

enum Msg {
    Level { percent: u32, muted: bool, context: GUID, front: String },
    Rebind,
}

static TX: Mutex<Option<Sender<Msg>>> = Mutex::new(None);

fn send(m: Msg) {
    if let Some(tx) = TX.lock().as_ref() {
        let _ = tx.send(m);
    }
}

fn front_app() -> String {
    let pid = super::apps_enum::window_pid(unsafe { GetForegroundWindow() });
    super::apps_enum::process_image_path(pid)
        .and_then(|p| p.rsplit('\\').next().map(str::to_string))
        .unwrap_or_else(|| "?".into())
}

/// Who a change's context GUID points to, when it is one we know.
pub fn who(context: &GUID) -> Option<&'static str> {
    if *context == super::audio::LUCENT_CONTEXT || *context == super::microphone::LUCENT_MIC_CONTEXT {
        Some("Herzbar")
    } else if *context == GUID::zeroed() {
        None
    } else {
        Some("another app")
    }
}

/// One exit.log line for a settled change.
pub fn line(from: Option<(u32, bool)>, to: (u32, bool), context: &GUID, front: &str) -> String {
    let fmt = |(p, m): (u32, bool)| if m { format!("{p}% muted") } else { format!("{p}%") };
    let by = match who(context) {
        Some(w) => format!("by {w} ({context:?})"),
        None => "no context".into(),
    };
    match from {
        Some(f) => format!("mic level: {} -> {} ({by}, front: {front})", fmt(f), fmt(to)),
        None => format!("mic level: now {} (front: {front})", fmt(to)),
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct LevelCallback;

impl IAudioEndpointVolumeCallback_Impl for LevelCallback_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        if let Some(d) = unsafe { data.as_ref() } {
            let percent = (d.fMasterVolume * 100.0).round().clamp(0.0, 100.0) as u32;
            send(Msg::Level { percent, muted: d.bMuted.as_bool(), context: d.guidEventContext, front: front_app() });
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DefaultCallback;

impl IMMNotificationClient_Impl for DefaultCallback_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _id: &PCWSTR) -> windows::core::Result<()> {
        if flow == eCapture && role == eConsole {
            send(Msg::Rebind);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &windows::Win32::Foundation::PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

struct Bound {
    endpoint: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl Drop for Bound {
    fn drop(&mut self) {
        unsafe {
            let _ = self.endpoint.UnregisterControlChangeNotify(&self.callback);
        }
    }
}

fn bind(enumerator: &IMMDeviceEnumerator) -> Option<(Bound, (u32, bool))> {
    unsafe {
        let device = enumerator.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?;
        let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
        let now = ((endpoint.GetMasterVolumeLevelScalar().unwrap_or(0.0) * 100.0).round() as u32, endpoint.GetMute().map(|m| m.as_bool()).unwrap_or(false));
        let callback: IAudioEndpointVolumeCallback = LevelCallback.into();
        endpoint.RegisterControlChangeNotify(&callback).ok()?;
        Some((Bound { endpoint, callback }, now))
    }
}

pub fn start() {
    let (tx, rx): (Sender<Msg>, Receiver<Msg>) = mpsc::channel();
    *TX.lock() = Some(tx);
    let _ = std::thread::Builder::new().name("lucent-micwatch".into()).spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return };
        let devices: IMMNotificationClient = DefaultCallback.into();
        let _ = enumerator.RegisterEndpointNotificationCallback(&devices);
        let (mut bound, mut level) = match bind(&enumerator) {
            Some((b, l)) => (Some(b), Some(l)),
            None => (None, None),
        };
        if let Some(l) = level {
            super::exit_log(&line(None, l, &GUID::zeroed(), &front_app()));
        }
        // A change waiting to settle: where it started, where it is, and who.
        let mut pending: Option<((u32, bool), GUID, String)> = None;
        loop {
            let msg = if pending.is_some() { rx.recv_timeout(SETTLE) } else { rx.recv().map_err(|_| RecvTimeoutError::Disconnected) };
            match msg {
                Ok(Msg::Level { percent, muted, context, front }) => {
                    if pending.is_none() {
                        pending = Some(((percent, muted), context, front));
                        continue;
                    }
                    if let Some(p) = pending.as_mut() {
                        p.0 = (percent, muted);
                        // The first app to touch it is the one named; a Herzbar change after another keeps the other.
                        if who(&p.1) == Some("Herzbar") && who(&context) != Some("Herzbar") {
                            p.1 = context;
                            p.2 = front;
                        }
                    }
                }
                Ok(Msg::Rebind) => {
                    drop(bound.take());
                    if let Some((b, l)) = bind(&enumerator) {
                        bound = Some(b);
                        super::exit_log(&format!("mic level: default recording device changed, {}", line(None, l, &GUID::zeroed(), &front_app()).trim_start_matches("mic level: ")));
                        level = Some(l);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Some((to, context, front)) = pending.take() {
                        if level != Some(to) {
                            super::exit_log(&line(level, to, &context, &front));
                        }
                        level = Some(to);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_name_the_change_and_who_made_it() {
        let other = GUID::from_u128(0x1234);
        assert_eq!(line(Some((75, false)), (42, false), &other, "Zoom.exe"), format!("mic level: 75% -> 42% (by another app ({other:?}), front: Zoom.exe)"));
        assert_eq!(line(Some((42, false)), (42, true), &super::super::audio::LUCENT_CONTEXT, "x").split(" (").next(), Some("mic level: 42% -> 42% muted"));
        assert!(line(Some((4, false)), (75, false), &GUID::zeroed(), "SystemSettings.exe").contains("no context, front: SystemSettings.exe"));
        assert_eq!(line(None, (75, false), &GUID::zeroed(), "x"), "mic level: now 75% (front: x)");
    }
}
