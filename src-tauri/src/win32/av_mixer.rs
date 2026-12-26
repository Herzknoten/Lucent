//! « Audio & Video » page, Audio tab (Richard, 2026-12-12: « OBS level of control » in the taskbar panel): live
//! level meters for the output, the microphone and every app; per-app output routing; the microphone strip
//! (device, gain, mute, « Listen to this device »); left / right balance; Windows' communications ducking.
//!
//! Per-app routing and « Listen » use Windows interfaces that are not documented (the ones EarTrumpet and Windows'
//! own Volume mixer page use): they can stop working after a Windows update, and the UI hides what fails.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
    eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ};
use windows::core::{GUID, HSTRING, Interface, PCWSTR};

use super::audio::{self, AppAudio};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppMix {
    #[serde(flatten)]
    pub app: AppAudio,
    /// The output this app is sent to (an id of `outputs`), `None` = Windows' default.
    pub route: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MixerState {
    pub outputs: Vec<Endpoint>,
    pub inputs: Vec<Endpoint>,
    /// -100 (left only) … 100 (right only); `None` on a mono output.
    pub balance: Option<i32>,
    pub input_volume: u32,
    pub input_muted: bool,
    /// « Listen to this device » on the default microphone; `None` when it cannot be read.
    pub listen: Option<bool>,
    pub apps: Vec<AppMix>,
    /// Per-app routing works on this Windows build.
    pub routing: bool,
    /// Windows' « When Windows detects communications activity »: 0 mute others, 1 reduce 80 %, 2 reduce 50 %, 3 nothing.
    pub ducking: u32,
}

// ------------------------------------------------------------------------------------------- pure helpers

/// Balance from the left / right channel levels (-100 … 100, positive = right louder).
pub fn balance_from(left: f32, right: f32) -> i32 {
    let top = left.max(right);
    if top <= 0.0001 {
        return 0;
    }
    (((right - left) / top) * 100.0).round().clamp(-100.0, 100.0) as i32
}

/// Left / right levels for `balance` at master level `master`: the louder side keeps the master level.
pub fn channels_for(master: f32, balance: i32) -> (f32, f32) {
    let b = balance.clamp(-100, 100) as f32 / 100.0;
    (master * (1.0 - b.max(0.0)), master * (1.0 + b.min(0.0)))
}

/// MMDevice id ("{0.0.0.00000000}.{guid}") as the audio policy names a render endpoint.
pub fn policy_id(id: &str) -> String {
    format!(r"\\?\SWD#MMDEVAPI#{id}#{{e6327cad-dcec-4949-ae8a-991e976a79d2}}")
}

/// Back from the policy form to the MMDevice id.
pub fn from_policy_id(p: &str) -> Option<String> {
    let rest = p.split_once("MMDEVAPI#")?.1;
    let id = rest.rsplit_once('#').map_or(rest, |(id, _)| id);
    (!id.is_empty()).then(|| id.to_string())
}

// ------------------------------------------------------------------------------------------- COM plumbing

fn with_com<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let out = f();
    if init {
        unsafe { CoUninitialize() };
    }
    out
}

fn enumerator() -> Result<IMMDeviceEnumerator, String> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(|e| format!("audio devices: {}", e.message()))
}

fn id_of(device: &IMMDevice) -> String {
    unsafe {
        let Ok(raw) = device.GetId() else { return String::new() };
        let s = raw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(raw.0 as *const _));
        s
    }
}

fn endpoints(e: &IMMDeviceEnumerator, flow: EDataFlow) -> Vec<Endpoint> {
    let default = unsafe { e.GetDefaultAudioEndpoint(flow, eConsole) }.map(|d| id_of(&d)).unwrap_or_default();
    let mut out = Vec::new();
    unsafe {
        let Ok(list) = e.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else { return out };
        for i in 0..list.GetCount().unwrap_or(0) {
            let Ok(d) = list.Item(i) else { continue };
            let id = id_of(&d);
            if !id.is_empty() {
                out.push(Endpoint { is_default: id == default, name: audio::device_name(&d), id });
            }
        }
    }
    out
}

fn default_volume(e: &IMMDeviceEnumerator, flow: EDataFlow) -> Result<IAudioEndpointVolume, String> {
    unsafe {
        let d = e.GetDefaultAudioEndpoint(flow, eConsole).map_err(|_| if flow == eCapture { "no microphone" } else { "no output device" }.to_string())?;
        d.Activate(CLSCTX_ALL, None).map_err(|e| e.message().to_string())
    }
}

/// « Listen to this device »: PKEY_AudioEndpoint (listen) {24dbb0fc-…},1 = on (VT_BOOL), ,0 = where to (default when empty).
const PKEY_LISTEN: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x24dbb0fc_9311_4b3d_9cf0_18ff155639d4), pid: 1 };

fn read_listen(e: &IMMDeviceEnumerator) -> Option<bool> {
    use windows::Win32::System::Com::StructuredStorage::PropVariantToBoolean;
    unsafe {
        let d = e.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?;
        let store = d.OpenPropertyStore(STGM_READ).ok()?;
        let v = store.GetValue(&PKEY_LISTEN).ok()?;
        Some(PropVariantToBoolean(&v).map(|b| b.as_bool()).unwrap_or(false))
    }
}

// ------------------------------------------------------------------------------------------- per-app routing

/// Windows.Media.Internal.AudioPolicyConfig's factory (Windows 10 21H2 and later). Only the last three slots are called;
/// every slot before them must still be declared (3 IInspectable + 19 others).
#[allow(non_snake_case, dead_code)]
mod factory {
use windows::Win32::Media::Audio::{EDataFlow, ERole};
use windows::core::{HRESULT, IUnknown, IUnknown_Vtbl, interface};
#[interface("ab3d4648-e242-459f-b02f-541c70306324")]
pub unsafe trait IAudioPolicyConfigFactory: IUnknown {
    pub fn i0(&self) -> HRESULT;
    pub fn i1(&self) -> HRESULT;
    pub fn i2(&self) -> HRESULT;
    pub fn s0(&self) -> HRESULT;
    pub fn s1(&self) -> HRESULT;
    pub fn s2(&self) -> HRESULT;
    pub fn s3(&self) -> HRESULT;
    pub fn s4(&self) -> HRESULT;
    pub fn s5(&self) -> HRESULT;
    pub fn s6(&self) -> HRESULT;
    pub fn s7(&self) -> HRESULT;
    pub fn s8(&self) -> HRESULT;
    pub fn s9(&self) -> HRESULT;
    pub fn s10(&self) -> HRESULT;
    pub fn s11(&self) -> HRESULT;
    pub fn s12(&self) -> HRESULT;
    pub fn s13(&self) -> HRESULT;
    pub fn s14(&self) -> HRESULT;
    pub fn s15(&self) -> HRESULT;
    pub fn s16(&self) -> HRESULT;
    pub fn s17(&self) -> HRESULT;
    pub fn s18(&self) -> HRESULT;
    pub fn SetPersistedDefaultAudioEndpoint(&self, pid: u32, flow: EDataFlow, role: ERole, device: *mut core::ffi::c_void) -> HRESULT;
    pub fn GetPersistedDefaultAudioEndpoint(&self, pid: u32, flow: EDataFlow, role: ERole, device: *mut *mut core::ffi::c_void) -> HRESULT;
    pub fn ClearAllPersistedApplicationDefaultEndpoints(&self) -> HRESULT;
}
}
use factory::IAudioPolicyConfigFactory;

fn policy_factory() -> Option<IAudioPolicyConfigFactory> {
    unsafe { windows::Win32::System::WinRT::RoGetActivationFactory(&HSTRING::from("Windows.Media.Internal.AudioPolicyConfig")).ok() }
}

fn get_route(f: &IAudioPolicyConfigFactory, pid: u32) -> Option<String> {
    let mut raw: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe {
        if f.GetPersistedDefaultAudioEndpoint(pid, eRender, eMultimedia, &mut raw).is_err() || raw.is_null() {
            return None;
        }
        let h: HSTRING = std::mem::transmute(raw);
        from_policy_id(&h.to_string())
    }
}

fn set_route(f: &IAudioPolicyConfigFactory, pid: u32, device: Option<&str>) -> Result<(), String> {
    let h = device.map(|d| HSTRING::from(policy_id(d))).unwrap_or_default();
    unsafe {
        let raw: *mut core::ffi::c_void = std::mem::transmute_copy(&h);
        for role in [eConsole, eMultimedia] {
            f.SetPersistedDefaultAudioEndpoint(pid, eRender, role, raw).ok().map_err(|e| format!("routing: {}", e.message()))?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------- state + commands

fn ducking() -> u32 {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let (k, v) = (super::wide(r"Software\Microsoft\Multimedia\Audio"), super::wide("UserDuckingPreference"));
    let mut value = 1u32; // Windows' default: reduce other sounds by 80 %
    let mut size = 4u32;
    unsafe {
        let _ = RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut value as *mut u32 as *mut _), Some(&mut size));
    }
    value.min(3)
}

pub fn state() -> Result<MixerState, String> {
    let apps = audio::sessions().unwrap_or_default();
    with_com(|| {
        let e = enumerator()?;
        let (balance, (input_volume, input_muted)) = unsafe {
            let balance = default_volume(&e, eRender).ok().and_then(|v| {
                (v.GetChannelCount().ok()? >= 2).then(|| balance_from(v.GetChannelVolumeLevelScalar(0).unwrap_or(0.0), v.GetChannelVolumeLevelScalar(1).unwrap_or(0.0)))
            });
            let input = default_volume(&e, eCapture)
                .map(|v| (audio::scalar_to_percent(v.GetMasterVolumeLevelScalar().unwrap_or(0.0)), v.GetMute().map(|m| m.as_bool()).unwrap_or(false)))
                .unwrap_or((0, false));
            (balance, input)
        };
        let factory = policy_factory();
        let apps = apps
            .into_iter()
            .map(|app| {
                let route = factory.as_ref().filter(|_| !app.is_system).and_then(|f| app.pids.iter().find_map(|p| get_route(f, *p)));
                AppMix { app, route }
            })
            .collect();
        Ok(MixerState {
            outputs: endpoints(&e, eRender),
            inputs: endpoints(&e, eCapture),
            balance,
            input_volume,
            input_muted,
            listen: read_listen(&e),
            apps,
            routing: factory.is_some(),
            ducking: ducking(),
        })
    })
}

pub fn set_balance(balance: i32) -> Result<(), String> {
    with_com(|| unsafe {
        let v = default_volume(&enumerator()?, eRender)?;
        let n = v.GetChannelCount().map_err(|e| e.message().to_string())?;
        if n < 2 {
            return Err("mono output".into());
        }
        let master = v.GetMasterVolumeLevelScalar().unwrap_or(0.5);
        let (l, r) = channels_for(master, balance);
        let _ = v.SetChannelVolumeLevelScalar(0, l, std::ptr::null());
        let _ = v.SetChannelVolumeLevelScalar(1, r, std::ptr::null());
        Ok(())
    })
}

pub fn set_input_device(id: &str) -> Result<(), String> {
    with_com(|| audio::set_default_endpoint(id))
}

pub fn set_input_volume(volume: u32) -> Result<(), String> {
    with_com(|| unsafe {
        default_volume(&enumerator()?, eCapture)?.SetMasterVolumeLevelScalar(volume.min(100) as f32 / 100.0, &super::audio::LUCENT_CONTEXT).map_err(|e| e.message().to_string())
    })
}

pub fn set_input_mute(muted: bool) -> Result<(), String> {
    with_com(|| unsafe { default_volume(&enumerator()?, eCapture)?.SetMute(muted, &super::audio::LUCENT_CONTEXT).map_err(|e| e.message().to_string()) })
}

pub fn set_listen(on: bool) -> Result<(), String> {
    use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
    use windows::Win32::Foundation::VARIANT_BOOL;
    use windows::Win32::System::Variant::VT_BOOL;
    with_com(|| unsafe {
        let e = enumerator()?;
        let d = e.GetDefaultAudioEndpoint(eCapture, eConsole).map_err(|_| "no microphone".to_string())?;
        let id = super::wide(&id_of(&d));
        let config: audio::policy::IPolicyConfig =
            CoCreateInstance(&audio::policy::CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL).map_err(|e| format!("IPolicyConfig: {e}"))?;
        let value = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_BOOL,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 { boolVal: VARIANT_BOOL(if on { -1 } else { 0 }) },
                }),
            },
        };
        config.SetPropertyValue(PCWSTR(id.as_ptr()), 0, &PKEY_LISTEN, &value as *const _ as *mut _).ok().map_err(|e| format!("listen: {}", e.message()))
    })
}

/// Sends every process of the app group to `device` (`None` = back to Windows' default).
pub fn set_app_route(pids: &[u32], device: Option<&str>) -> Result<(), String> {
    with_com(|| {
        let f = policy_factory().ok_or("per-app routing is not available on this Windows build")?;
        for pid in pids {
            set_route(&f, *pid, device)?;
        }
        Ok(())
    })
}

pub fn set_ducking(mode: u32) -> Result<(), String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RegSetKeyValueW};
    let (k, v) = (super::wide(r"Software\Microsoft\Multimedia\Audio"), super::wide("UserDuckingPreference"));
    let value = mode.min(3);
    let err = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), REG_DWORD.0, Some(&value as *const u32 as *const _), 4) };
    if err.is_ok() { Ok(()) } else { Err(format!("ducking: {err:?}")) }
}

// ------------------------------------------------------------------------------------------- level meters

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Levels {
    /// Peak 0..1 of the default output, the default microphone, and each process id playing.
    pub output: f32,
    pub input: f32,
    pub apps: HashMap<u32, f32>,
}

static SUBS: Lazy<Mutex<HashMap<String, Instant>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static RUNNING: AtomicBool = AtomicBool::new(false);
const STALE: Duration = Duration::from_secs(8);
const TICK: Duration = Duration::from_millis(50);

/// The Audio tab is open in `label` (`on`, repeated every few seconds) or closed.
pub fn subscribe(app: &AppHandle, label: &str, on: bool) {
    if on {
        SUBS.lock().insert(label.to_string(), Instant::now());
        if !RUNNING.swap(true, Ordering::SeqCst) {
            let app = app.clone();
            if std::thread::Builder::new().name("lucent-av-meters".into()).spawn(move || meters(app)).is_err() {
                RUNNING.store(false, Ordering::SeqCst);
            }
        }
    } else {
        SUBS.lock().remove(label);
    }
}

fn any_subscriber() -> bool {
    let mut subs = SUBS.lock();
    subs.retain(|_, t| t.elapsed() < STALE);
    !subs.is_empty()
}

struct Meters {
    /// The default devices these meters belong to (empty: there is none).
    out_id: String,
    in_id: String,
    /// Something could not be opened or stopped answering: open everything again at the next look.
    broken: bool,
    output: Option<IAudioMeterInformation>,
    input: Option<IAudioMeterInformation>,
    /// A microphone reads 0 unless something records from it: the page keeps a silent shared stream open meanwhile.
    _mic_stream: Option<(windows::Win32::Media::Audio::IAudioClient, windows::Win32::Media::Audio::IAudioCaptureClient)>,
    sessions: Vec<(u32, IAudioMeterInformation)>,
}

/// The default output and microphone.
fn default_devices(e: &IMMDeviceEnumerator) -> (Option<IMMDevice>, Option<IMMDevice>) {
    unsafe { (e.GetDefaultAudioEndpoint(eRender, eConsole).ok(), e.GetDefaultAudioEndpoint(eCapture, eConsole).ok()) }
}

/// A meter for every session on the output. A new manager each time: one kept open does not promise to list the
/// sessions that came after it.
fn session_meters(out_dev: Option<&IMMDevice>) -> Vec<(u32, IAudioMeterInformation)> {
    let mut sessions = Vec::new();
    unsafe {
        if let Some(manager) = out_dev.and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None).ok()) {
            if let Ok(list) = manager.GetSessionEnumerator() {
                for i in 0..list.GetCount().unwrap_or(0) {
                    let Ok(control) = list.GetSession(i) else { continue };
                    let Ok(c2) = control.cast::<IAudioSessionControl2>() else { continue };
                    let pid = c2.GetProcessId().unwrap_or(0);
                    if let Ok(m) = control.cast::<IAudioMeterInformation>() {
                        sessions.push((pid, m));
                    }
                }
            }
        }
    }
    sessions
}

fn open_meters(out_dev: Option<IMMDevice>, in_dev: Option<IMMDevice>) -> Meters {
    use windows::Win32::Media::Audio::{AUDCLNT_SHAREMODE_SHARED, IAudioCaptureClient, IAudioClient};
    unsafe {
        let output = out_dev.as_ref().and_then(|d| d.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None).ok());
        let input = in_dev.as_ref().and_then(|d| d.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None).ok());
        // Not on a Bluetooth microphone: an open stream forces the headset into hands-free mode (garbled playback).
        let streamed = in_dev.as_ref().filter(|d| !audio::is_bluetooth(d));
        let mic_stream = streamed.and_then(|d| {
            let client: IAudioClient = d.Activate(CLSCTX_ALL, None).ok()?;
            let fmt = client.GetMixFormat().ok()?;
            let ok = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, fmt, None).is_ok();
            CoTaskMemFree(Some(fmt as *const _));
            if !ok {
                return None;
            }
            let capture: IAudioCaptureClient = client.GetService().ok()?;
            client.Start().ok()?;
            Some((client, capture))
        });
        Meters {
            out_id: out_dev.as_ref().map(id_of).unwrap_or_default(),
            in_id: in_dev.as_ref().map(id_of).unwrap_or_default(),
            broken: (out_dev.is_some() && output.is_none()) || (in_dev.is_some() && input.is_none()) || (streamed.is_some() && mic_stream.is_none()),
            output,
            input,
            _mic_stream: mic_stream,
            sessions: session_meters(out_dev.as_ref()),
        }
    }
}

impl Meters {
    /// Drains the silent microphone stream (its data is not used).
    fn drain(&mut self) {
        let Some((_, capture)) = &self._mic_stream else { return };
        unsafe {
            loop {
                match capture.GetNextPacketSize() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(_) => {
                        self.broken = true;
                        break;
                    }
                }
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                if capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None).is_err() {
                    self.broken = true;
                    break;
                }
                let _ = capture.ReleaseBuffer(frames);
            }
        }
    }

    fn read(&mut self) -> Levels {
        let mut failed = false;
        let mut peak = |m: &Option<IAudioMeterInformation>| {
            m.as_ref().map_or(0.0, |m| {
                unsafe { m.GetPeakValue() }.unwrap_or_else(|_| {
                    failed = true;
                    0.0
                })
            })
        };
        let (output, input) = (peak(&self.output), peak(&self.input));
        self.broken |= failed;
        let mut apps: HashMap<u32, f32> = HashMap::new();
        for (pid, m) in &self.sessions {
            let p = unsafe { m.GetPeakValue() }.unwrap_or(0.0);
            let slot = apps.entry(*pid).or_insert(0.0);
            *slot = slot.max(p);
        }
        Levels { output, input, apps }
    }
}

impl Drop for Meters {
    fn drop(&mut self) {
        if let Some((client, _)) = &self._mic_stream {
            unsafe {
                let _ = client.Stop();
            }
        }
    }
}

fn meters(app: AppHandle) {
    let _ = with_com(|| {
        let e = enumerator()?;
        let mut m: Option<Meters> = None;
        let mut opened = Instant::now();
        while any_subscriber() {
            // Sessions come and go, the default devices change: look every second. The endpoint meters and the
            // microphone stream stay open meanwhile, unless their device changed or failed (a device that is no
            // longer the default does not fail).
            if m.is_none() || opened.elapsed() >= Duration::from_secs(1) {
                let (out_dev, in_dev) = default_devices(&e);
                let id = |d: &Option<IMMDevice>| d.as_ref().map(id_of).unwrap_or_default();
                match &mut m {
                    Some(m) if !m.broken && m.out_id == id(&out_dev) && m.in_id == id(&in_dev) => m.sessions = session_meters(out_dev.as_ref()),
                    _ => {
                        drop(m.take());
                        m = Some(open_meters(out_dev, in_dev));
                    }
                }
                opened = Instant::now();
            }
            if let Some(m) = &mut m {
                m.drain();
                let _ = app.emit("av:levels", m.read());
            }
            std::thread::sleep(TICK);
        }
        Ok(())
    });
    RUNNING.store(false, Ordering::SeqCst);
    // A subscriber that arrived while the loop was ending: start again.
    if any_subscriber() && !RUNNING.swap(true, Ordering::SeqCst) {
        let _ = std::thread::Builder::new().name("lucent-av-meters".into()).spawn(move || meters(app));
    }
}

#[cfg(test)]
mod tests {
    use super::{balance_from, channels_for, from_policy_id, policy_id};

    #[test]
    fn balance_round_trips() {
        assert_eq!(balance_from(0.5, 0.5), 0);
        assert_eq!(balance_from(0.0, 0.0), 0);
        let (l, r) = channels_for(0.8, 50);
        assert!((l - 0.4).abs() < 1e-6 && (r - 0.8).abs() < 1e-6);
        assert_eq!(balance_from(l, r), 50);
        let (l, r) = channels_for(0.8, -100);
        assert!((l - 0.8).abs() < 1e-6 && r.abs() < 1e-6);
        assert_eq!(balance_from(l, r), -100);
    }

    #[test]
    fn policy_ids_round_trip() {
        let id = "{0.0.0.00000000}.{5b1c3e2a-1111-2222-3333-444455556666}";
        assert_eq!(policy_id(id), r"\\?\SWD#MMDEVAPI#{0.0.0.00000000}.{5b1c3e2a-1111-2222-3333-444455556666}#{e6327cad-dcec-4949-ae8a-991e976a79d2}");
        assert_eq!(from_policy_id(&policy_id(id)).as_deref(), Some(id));
        assert_eq!(from_policy_id(""), None);
    }
}
