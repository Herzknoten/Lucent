//! « Bluetooth … » list (Start menu quick settings, Quick Toggles flyout): paired Bluetooth Classic and LE devices with
//! their connection state and kind (from their device nodes, instant), then the unpaired ones Windows sees nearby
//! (association-endpoint watcher, a few seconds). A nearby device can be paired from Herzbar (`pair`, no-PIN pairing; one that
//! needs a PIN fails and the UI opens Windows' page). A paired audio device (headphones, speakers) connects and
//! disconnects from Herzbar (`set_audio_connected`, the Bluetooth audio driver's one-shot reconnect / disconnect, as
//! Windows' own Quick Settings does); other kinds have no public API for it: a click opens Windows' Bluetooth page. Battery levels are not exposed by a documented endpoint property, so none is shown.

use serde::Serialize;
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
use windows_collections::{IIterable, IMapView};
use windows::Foundation::IReference;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{HSTRING, IInspectable, Interface};

/// Unpaired Bluetooth Classic and LE association endpoints (nearby devices).
const NEARBY_AQS: &str = "(System.Devices.Aep.ProtocolId:=\"{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\" OR System.Devices.Aep.ProtocolId:=\"{bb7bb05e-5972-42b5-94fc-76eaa7084d49}\") AND System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#False";
/// Paired devices' own device nodes (Classic \`BTHENUM\Dev_…\`, LE \`BTHLE\Dev_…\`; their service children are excluded).
/// The association-endpoint query for the same list waited 30 s on a test PC with the radio on.
const PAIRED_AQS: &str = r#"System.Devices.DeviceInstanceId:~<"BTHENUM\DEV_" OR System.Devices.DeviceInstanceId:~<"BTHLE\DEV_""#;
/// DEVPKEY_Bluetooth device-node properties: connected now, and the Classic class of device.
const NODE_CONNECTED: &str = "{83DA6326-97A6-4088-9453-A1923F573B29} 15";
const NODE_COD: &str = "{2BD67D8B-8BEB-48D5-87E0-6CDA3428040A} 10";
const COD_MAJOR: &str = "System.Devices.Aep.Bluetooth.Cod.Major";
const LE_CATEGORY: &str = "System.Devices.Aep.Bluetooth.Le.Appearance.Category";

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BtDevice {
    pub id: String,
    pub name: String,
    /// "audio" | "mouse" | "keyboard" | "phone" | "controller" | "computer" | "other".
    pub kind: &'static str,
    pub connected: bool,
    /// false = seen nearby, not paired yet.
    pub paired: bool,
}

/// Bluetooth Classic major device class (Cod bits 8..12) + LE appearance category -> icon kind; the
/// name separates keyboards / mice / gamepads, which share the peripheral class.
pub fn kind_of(cod_major: Option<u16>, le_category: Option<u16>, name: &str) -> &'static str {
    let lower = name.to_lowercase();
    let named = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    match (cod_major, le_category) {
        (Some(4), _) => "audio",
        (Some(2), _) => "phone",
        (Some(1), _) => "computer",
        (Some(5), _) if named(&["keyboard", "clavier", "keys"]) => "keyboard",
        (Some(5), _) if named(&["controller", "gamepad", "manette", "xbox", "dualsense", "dualshock", "joy"]) => "controller",
        (Some(5), _) => "mouse",
        // LE appearance categories (Bluetooth Assigned Numbers): 15 HID, 1 phone, 2 computer, 33 audio sink, 37 earbud…
        (_, Some(15)) if named(&["keyboard", "clavier", "keys"]) => "keyboard",
        (_, Some(15)) if named(&["controller", "gamepad", "manette", "xbox"]) => "controller",
        (_, Some(15)) => "mouse",
        (_, Some(1)) => "phone",
        (_, Some(2)) => "computer",
        (_, Some(33..=37)) => "audio",
        _ if named(&["buds", "airpods", "headphone", "headset", "casque", "speaker", "enceinte", "earbuds", "wh-", "wf-"]) => "audio",
        _ if named(&["controller", "gamepad", "manette", "xbox", "dualsense"]) => "controller",
        _ => "other",
    }
}

fn prop<T: windows::core::RuntimeType + 'static>(map: &IMapView<HSTRING, IInspectable>, key: &str) -> Option<T> {
    let value = map.Lookup(&HSTRING::from(key)).ok()?;
    value.cast::<IReference<T>>().ok()?.Value().ok()
}

fn keys(keys: &[&str]) -> IIterable<HSTRING> {
    IIterable::<HSTRING>::from(keys.iter().map(|k| HSTRING::from(*k)).collect::<Vec<_>>())
}

/// Connected first, then by name; the same device is often listed twice (Classic + LE): one row per name, the
/// connected one, else the one whose kind is known.
fn tidy(mut out: Vec<BtDevice>) -> Vec<BtDevice> {
    out.sort_by(|a, b| {
        b.connected.cmp(&a.connected).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then((a.kind == "other").cmp(&(b.kind == "other")))
    });
    out.dedup_by(|b, a| a.name.eq_ignore_ascii_case(&b.name));
    out
}

fn with_com<T>(f: impl FnOnce() -> windows::core::Result<T>) -> Result<T, String> {
    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let out = f().map_err(|e| e.message().to_string());
    if init {
        unsafe { CoUninitialize() };
    }
    out
}

/// Paired devices, from their device nodes (milliseconds, radio on or off).
pub fn devices() -> Result<Vec<BtDevice>, String> {
    with_com(|| {
        let found = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(&HSTRING::from(PAIRED_AQS), &keys(&[NODE_CONNECTED, NODE_COD]), DeviceInformationKind::Device)?.join()?;
        let mut out = Vec::new();
        for info in found {
            let name = info.Name()?.to_string();
            if name.is_empty() {
                continue;
            }
            let map = info.Properties()?;
            let connected = prop::<bool>(&map, NODE_CONNECTED).unwrap_or(false);
            // Class of device: major class in bits 8..12 (LE nodes carry none: the name decides).
            let major = prop::<u32>(&map, NODE_COD).map(|cod| ((cod >> 8) & 0x1f) as u16);
            out.push(BtDevice { id: info.Id()?.to_string(), kind: kind_of(major, None, &name), name, connected, paired: true });
        }
        Ok(tidy(out))
    })
}

/// How long a nearby scan listens at most. A `FindAll` over the same query waits for the whole Bluetooth inquiry
/// and never returned on a test PC (60 s+): a watcher collects what shows up in this window instead.
const NEARBY_SCAN: std::time::Duration = std::time::Duration::from_secs(6);

/// Unpaired devices seen nearby within `NEARBY_SCAN` (sooner if Windows ends its enumeration first).
pub fn nearby() -> Result<Vec<BtDevice>, String> {
    use std::sync::{Arc, Mutex, mpsc};
    use windows::Devices::Enumeration::DeviceWatcher;
    use windows::Foundation::TypedEventHandler;
    with_com(|| {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let watcher = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(&HSTRING::from(NEARBY_AQS), &keys(&[COD_MAJOR, LE_CATEGORY]), DeviceInformationKind::AssociationEndpoint)?;
        let sink = seen.clone();
        watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, info| {
            let Some(info) = info.as_ref() else { return Ok(()) };
            let name = info.Name()?.to_string();
            if !name.is_empty() {
                let map = info.Properties()?;
                let kind = kind_of(prop::<u16>(&map, COD_MAJOR), prop::<u16>(&map, LE_CATEGORY), &name);
                sink.lock().unwrap().push(BtDevice { id: info.Id()?.to_string(), name, kind, connected: false, paired: false });
            }
            Ok(())
        }))?;
        let (done, wait) = mpsc::channel();
        watcher.EnumerationCompleted(&TypedEventHandler::<DeviceWatcher, IInspectable>::new(move |_, _| {
            let _ = done.send(());
            Ok(())
        }))?;
        watcher.Start()?;
        let _ = wait.recv_timeout(NEARBY_SCAN);
        let _ = watcher.Stop();
        let out = std::mem::take(&mut *seen.lock().unwrap());
        Ok(tidy(out))
    })
}

/// Pairs a nearby device (no-PIN pairing). `Err("pin")` when it needs a PIN or a confirmation Herzbar cannot show:
/// the UI then opens Windows' Bluetooth page.
pub fn pair(id: &str) -> Result<(), String> {
    use windows::Devices::Enumeration::DevicePairingResultStatus as S;
    let status = with_com(|| DeviceInformation::CreateFromIdAsync(&HSTRING::from(id))?.join()?.Pairing()?.PairAsync()?.join()?.Status())?;
    match status {
        S::Paired | S::AlreadyPaired => Ok(()),
        S::AuthenticationFailure | S::AuthenticationNotAllowed | S::RejectedByHandler | S::PairingCanceled | S::NoSupportedProfiles => Err("pin".into()),
        other => Err(format!("pairing failed ({})", other.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::kind_of;

    #[test]
    fn device_classes_map_to_icons() {
        assert_eq!(kind_of(Some(4), None, "WH-1000XM4"), "audio");
        assert_eq!(kind_of(Some(5), None, "MX Keys"), "keyboard");
        assert_eq!(kind_of(Some(5), None, "MX Master 3"), "mouse");
        assert_eq!(kind_of(Some(5), None, "Xbox Wireless Controller"), "controller");
        assert_eq!(kind_of(Some(2), None, "Pixel 8"), "phone");
        assert_eq!(kind_of(None, Some(15), "Logi POP Keys"), "keyboard");
        assert_eq!(kind_of(None, Some(15), "Pebble M350"), "mouse");
        assert_eq!(kind_of(None, None, "Galaxy Buds2"), "audio");
        assert_eq!(kind_of(None, None, "Thermostat"), "other");
    }

    /// Live: the nearby scan ends on its own (it used to hang) and lists only unpaired devices.
    #[test]
    #[ignore]
    fn nearby_scan_returns_in_time() {
        let t = std::time::Instant::now();
        let found = super::nearby().expect("scan");
        assert!(t.elapsed() < super::NEARBY_SCAN + std::time::Duration::from_secs(3));
        assert!(found.iter().all(|d| !d.paired));
        println!("{} nearby in {:?}: {:?}", found.len(), t.elapsed(), found.iter().map(|d| &d.name).collect::<Vec<_>>());
        let t = std::time::Instant::now();
        let paired = super::devices().expect("paired");
        println!("{} paired in {:?}", paired.len(), t.elapsed());
        assert!(paired.iter().all(|d| d.paired) && t.elapsed() < std::time::Duration::from_secs(2));
    }
}

/// DEVPKEY / PKEY_Device_ContainerId: the physical device an audio endpoint belongs to.
const PKEY_DEVICE_CONTAINER_ID: windows::Win32::Foundation::PROPERTYKEY =
    windows::Win32::Foundation::PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c), pid: 2 };

/// Richard, 2026-12-12: « bluetooth as well, you fixed wifi, didn't fix these »: connect / disconnect a paired
/// Bluetooth audio device from the panel. Its audio endpoints (found by container id, connected or not) lead through
/// their device topology to the Bluetooth audio driver's kernel-streaming filters, which take a one-shot
/// reconnect / disconnect. Returns how many filters took it; `Err("not-audio")` when the device has no audio endpoint.
pub fn set_audio_connected(id: &str, connect: bool) -> Result<u32, String> {
    use windows::Win32::Media::Audio::{
        DEVICE_STATE_ACTIVE, DEVICE_STATE_UNPLUGGED, IDeviceTopology, IMMDeviceEnumerator, IPart, MMDeviceEnumerator, eAll,
    };
    use windows::Win32::Media::KernelStreaming::{
        IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0, KSPROPERTY_ONESHOT_DISCONNECT, KSPROPERTY_ONESHOT_RECONNECT, KSPROPERTY_TYPE_GET,
        KSPROPSETID_BtAudio,
    };
    use windows::Win32::System::Com::StructuredStorage::PropVariantToGUID;
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
    let id = id.to_string();
    with_com(move || unsafe {
        let info = DeviceInformation::CreateFromIdAsyncAdditionalProperties(&HSTRING::from(id.as_str()), &keys(&["System.Devices.ContainerId"]))?.join()?;
        let Some(container) = prop::<windows::core::GUID>(&info.Properties()?, "System.Devices.ContainerId") else {
            return Err(windows::core::Error::new(windows::core::HRESULT(0x80070490u32 as i32), "not-audio"));
        };
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let endpoints = enumerator.EnumAudioEndpoints(eAll, windows::Win32::Media::Audio::DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0))?;
        let mut filters: Vec<String> = Vec::new();
        for i in 0..endpoints.GetCount()? {
            let Ok(endpoint) = endpoints.Item(i) else { continue };
            let same = endpoint
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| store.GetValue(&PKEY_DEVICE_CONTAINER_ID))
                .and_then(|value| PropVariantToGUID(&value))
                .is_ok_and(|g| g == container);
            if !same {
                continue;
            }
            // Endpoint -> its connector -> the connector it plugs into, on the driver's filter.
            let filter = (|| -> windows::core::Result<String> {
                let topology: IDeviceTopology = endpoint.Activate(CLSCTX_ALL, None)?;
                let part: IPart = topology.GetConnector(0)?.GetConnectedTo()?.cast()?;
                let raw = part.GetTopologyObject()?.GetDeviceId()?;
                let s = raw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(raw.0 as *const _));
                Ok(s)
            })();
            if let Ok(f) = filter {
                if !f.is_empty() && !filters.contains(&f) {
                    filters.push(f);
                }
            }
        }
        if filters.is_empty() {
            return Err(windows::core::Error::new(windows::core::HRESULT(0x80070490u32 as i32), "not-audio"));
        }
        let which = if connect { KSPROPERTY_ONESHOT_RECONNECT } else { KSPROPERTY_ONESHOT_DISCONNECT };
        let mut done = 0;
        for f in &filters {
            let wide: Vec<u16> = f.encode_utf16().chain(Some(0)).collect();
            let Ok(device) = enumerator.GetDevice(windows::core::PCWSTR(wide.as_ptr())) else { continue };
            let Ok(control) = device.Activate::<IKsControl>(CLSCTX_ALL, None) else { continue };
            let property = KSIDENTIFIER { Anonymous: KSIDENTIFIER_0 { Anonymous: KSIDENTIFIER_0_0 { Set: KSPROPSETID_BtAudio, Id: which.0 as u32, Flags: KSPROPERTY_TYPE_GET } } };
            let mut returned = 0u32;
            if control.KsProperty(&property, std::mem::size_of::<KSIDENTIFIER>() as u32, std::ptr::null_mut(), 0, &mut returned).is_ok() {
                done += 1;
            }
        }
        Ok(done)
    })
}
