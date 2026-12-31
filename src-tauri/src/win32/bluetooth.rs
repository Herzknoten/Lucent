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
/// DEVPKEY_Bluetooth_Battery: the figure Windows' own Bluetooth page shows. It sits on the device's node or on one of
/// its service nodes (hands-free), so every Bluetooth node is read and matched to the device by container.
const NODE_BATTERY: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";
const NODE_CONTAINER: &str = "System.Devices.ContainerId";
const ALL_BT_NODES_AQS: &str = r#"System.Devices.DeviceInstanceId:~<"BTHENUM\" OR System.Devices.DeviceInstanceId:~<"BTHLE\""#;

/// Pure: the battery of the device in `container`, from every node's (container, battery). Several nodes of one
/// device may report: the lowest plausible figure wins (a service node can lag behind at 100).
pub fn battery_of(container: Option<u128>, nodes: &[(Option<u128>, Option<u8>)]) -> Option<u8> {
    let container = container?;
    nodes.iter().filter(|(c, _)| *c == Some(container)).filter_map(|(_, b)| *b).filter(|b| *b <= 100).min()
}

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
    /// Battery in percent, when the device reports one to Windows (build 155). Earbuds give one figure, not each bud.
    pub battery: Option<u8>,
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
        let found = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(&HSTRING::from(PAIRED_AQS), &keys(&[NODE_CONNECTED, NODE_COD, NODE_CONTAINER]), DeviceInformationKind::Device)?.join()?;
        // Batteries: best effort, the list never fails over them.
        let mut levels: Vec<(Option<u128>, Option<u8>)> = Vec::new();
        if let Ok(all) = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(&HSTRING::from(ALL_BT_NODES_AQS), &keys(&[NODE_BATTERY, NODE_CONTAINER]), DeviceInformationKind::Device).and_then(|op| op.join()) {
            for info in all {
                let Ok(map) = info.Properties() else { continue };
                let battery = prop::<u8>(&map, NODE_BATTERY);
                if battery.is_some() {
                    levels.push((prop::<windows::core::GUID>(&map, NODE_CONTAINER).map(|g| g.to_u128()), battery));
                }
            }
        }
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
            let battery = battery_of(prop::<windows::core::GUID>(&map, NODE_CONTAINER).map(|g| g.to_u128()), &levels);
            out.push(BtDevice { id: info.Id()?.to_string(), kind: kind_of(major, None, &name), name, connected, paired: true, battery });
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
                sink.lock().unwrap().push(BtDevice { id: info.Id()?.to_string(), name, kind, connected: false, paired: false, battery: None });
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
///
/// Build 155 (Richard, 2026-12-15: AirPods in pairing mode, « the system cannot find the file specified »): the id
/// comes from an association-endpoint scan and must be opened as that kind; opened as the default kind (a device
/// interface) Windows does not find it. Pairing also goes through the custom ceremony and accepts « confirm only »
/// (what earbuds and headphones use): the plain call needs a window of ours for Windows' prompt, and Herzbar has none.
pub fn pair(id: &str) -> Result<(), String> {
    use windows::Devices::Enumeration::{DeviceInformationCustomPairing, DevicePairingKinds, DevicePairingRequestedEventArgs, DevicePairingResultStatus as S};
    use windows::Foundation::TypedEventHandler;
    let status = with_com(|| {
        let id = HSTRING::from(id);
        let info = match DeviceInformation::CreateFromIdAsyncWithKindAndAdditionalProperties(&id, &keys(&[]), DeviceInformationKind::AssociationEndpoint).and_then(|op| op.join()) {
            Ok(info) => info,
            Err(_) => DeviceInformation::CreateFromIdAsync(&id)?.join()?,
        };
        let pairing = info.Pairing()?;
        if pairing.IsPaired()? {
            return Ok(S::AlreadyPaired);
        }
        let custom = pairing.Custom()?;
        custom.PairingRequested(&TypedEventHandler::<DeviceInformationCustomPairing, DevicePairingRequestedEventArgs>::new(|_, args| {
            if let Some(args) = args.as_ref() {
                if args.PairingKind()? == DevicePairingKinds::ConfirmOnly {
                    args.Accept()?;
                }
            }
            Ok(())
        }))?;
        custom.PairAsync(DevicePairingKinds::ConfirmOnly)?.join()?.Status()
    });
    super::exit_log(&format!("bluetooth: pair -> {}", match &status {
        Ok(s) => format!("status {}", s.0),
        Err(e) => format!("error {e}"),
    }));
    match status? {
        S::Paired | S::AlreadyPaired => Ok(()),
        S::AuthenticationFailure | S::AuthenticationNotAllowed | S::RejectedByHandler | S::PairingCanceled | S::NoSupportedProfiles | S::RequiredHandlerNotRegistered => Err("pin".into()),
        S::NotReadyToPair | S::ConnectionRejected | S::AuthenticationTimeout => Err("The device did not answer. Put it back in pairing mode and try again.".into()),
        other => Err(format!("pairing failed ({})", other.0)),
    }
}

/// Pure: the container ids to look for audio endpoints under, for the clicked paired device: its own first, then
/// those of the other nodes with its name (earbuds are one Classic and one LE node, and the list shows one of them).
pub fn containers_for(id: &str, nodes: &[(String, String, Option<u128>)]) -> Vec<u128> {
    let Some((_, name, own)) = nodes.iter().find(|(i, _, _)| i.eq_ignore_ascii_case(id)) else { return Vec::new() };
    let mut out: Vec<u128> = own.iter().copied().collect();
    for (_, n, c) in nodes {
        if let Some(c) = c.filter(|c| n.eq_ignore_ascii_case(name) && !out.contains(c)) {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------- low accessory batteries
// Build 160 (Richard, 2026-12-16): a keyboard or mouse about to run out says so once at 20% and once at 10%.

const LOW_KV: &str = "accessory_levels";
const LOW_AT: [u8; 2] = [20, 10];
static LOW: parking_lot::Mutex<Vec<(String, u8)>> = parking_lot::Mutex::new(Vec::new());

/// Pure. The accessories that just fell to or under a warning level they were above before (or were never seen).
pub fn low_alerts(before: &std::collections::HashMap<String, u8>, now: &[(String, u8)]) -> Vec<(String, u8)> {
    now.iter()
        .filter(|(name, level)| LOW_AT.iter().any(|at| level <= at && before.get(name).is_none_or(|was| was > at)))
        .cloned()
        .collect()
}

/// Connected accessories at or under 20%, for the mark on the battery icon.
pub fn low_now() -> Vec<(String, u8)> {
    LOW.lock().clone()
}

fn check_low(app: &tauri::AppHandle) {
    use tauri::Manager;
    let Ok(list) = devices() else { return };
    let now: Vec<(String, u8)> = list.iter().filter(|d| d.connected).filter_map(|d| d.battery.map(|b| (d.name.clone(), b))).collect();
    *LOW.lock() = now.iter().filter(|(_, b)| *b <= LOW_AT[0]).cloned().collect();
    let db = &app.state::<crate::AppState>().db;
    let mut before: std::collections::HashMap<String, u8> = db.kv_get(LOW_KV).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
    for (name, level) in low_alerts(&before, &now) {
        super::exit_log(&format!("accessory battery: {name} {level}%"));
        super::window_manager::push_toast(
            app,
            serde_json::json!({
                "id": format!("accessory-{}", name.to_ascii_lowercase()),
                "kind": "system",
                "title": format!("{name}: battery {level}%"),
                "subtitle": if level <= LOW_AT[1] { "Charge it soon." } else { "Getting low." },
            }),
        );
    }
    for (name, level) in &now {
        before.insert(name.clone(), *level);
    }
    if let Ok(json) = serde_json::to_string(&before) {
        let _ = db.kv_set(LOW_KV, &json);
    }
}

pub fn start_low_watch(app: tauri::AppHandle) {
    let _ = std::thread::Builder::new().name("lucent-accessories".into()).spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(60));
        loop {
            check_low(&app);
            std::thread::sleep(std::time::Duration::from_secs(600));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::kind_of;

    #[test]
    fn an_accessory_warns_once_at_twenty_and_once_at_ten() {
        use std::collections::HashMap;
        let at = |n: u8| vec![("MX Keys".to_string(), n)];
        let was = |n: u8| HashMap::from([("MX Keys".to_string(), n)]);
        assert_eq!(super::low_alerts(&was(25), &at(20)), at(20));
        assert!(super::low_alerts(&was(20), &at(18)).is_empty());
        assert_eq!(super::low_alerts(&was(11), &at(10)), at(10));
        assert!(super::low_alerts(&was(10), &at(9)).is_empty());
        // Straight from 30 to 8: one notice, not two.
        assert_eq!(super::low_alerts(&was(30), &at(8)).len(), 1);
        // Never seen before and already low: said once; a healthy one says nothing.
        assert_eq!(super::low_alerts(&HashMap::new(), &at(15)), at(15));
        assert!(super::low_alerts(&HashMap::new(), &at(80)).is_empty());
        // Charged and falling again warns again.
        assert_eq!(super::low_alerts(&was(90), &at(19)), at(19));
    }

    #[test]
    fn a_battery_is_matched_by_container_and_the_lowest_figure_wins() {
        let nodes = [(Some(1), Some(100)), (Some(1), Some(64)), (Some(2), Some(30)), (None, Some(5)), (Some(3), Some(250))];
        assert_eq!(super::battery_of(Some(1), &nodes), Some(64));
        assert_eq!(super::battery_of(Some(2), &nodes), Some(30));
        assert_eq!(super::battery_of(Some(3), &nodes), None);
        assert_eq!(super::battery_of(Some(9), &nodes), None);
        assert_eq!(super::battery_of(None, &nodes), None);
    }

    #[test]
    fn a_paired_device_brings_the_containers_of_its_twin_nodes() {
        let n = |id: &str, name: &str, c: Option<u128>| (id.to_string(), name.to_string(), c);
        let nodes = [n("BTHLE\\DEV_A", "AirPods Pro", Some(2)), n("BTHENUM\\DEV_A", "airpods pro", Some(1)), n("BTHENUM\\DEV_B", "MX Keys", Some(9)), n("BTHLE\\DEV_C", "Pebble", None)];
        assert_eq!(super::containers_for("bthle\\dev_a", &nodes), vec![2, 1]);
        assert_eq!(super::containers_for("BTHENUM\\DEV_B", &nodes), vec![9]);
        assert!(super::containers_for("BTHLE\\DEV_C", &nodes).is_empty());
        assert!(super::containers_for("gone", &nodes).is_empty());
    }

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
    let out = with_com(move || unsafe {
        // Build 155 (Richard, 2026-12-15: « the system cannot find the file specified » on his paired AirPods): the id
        // is a device node's, and opening it again by id as the default kind (a device interface) is what Windows
        // could not find. The paired nodes are listed again the way the panel lists them, with their container.
        let found = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(&HSTRING::from(PAIRED_AQS), &keys(&["System.Devices.ContainerId"]), DeviceInformationKind::Device)?.join()?;
        let mut nodes: Vec<(String, String, Option<u128>)> = Vec::new();
        for info in found {
            let container = info.Properties().ok().and_then(|map| prop::<windows::core::GUID>(&map, "System.Devices.ContainerId")).map(|g| g.to_u128());
            nodes.push((info.Id()?.to_string(), info.Name()?.to_string(), container));
        }
        let containers = containers_for(&id, &nodes);
        if containers.is_empty() {
            return Err(windows::core::Error::new(windows::core::HRESULT(0x80070490u32 as i32), "not-audio"));
        }
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let endpoints = enumerator.EnumAudioEndpoints(eAll, windows::Win32::Media::Audio::DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0))?;
        let mut filters: Vec<String> = Vec::new();
        for i in 0..endpoints.GetCount()? {
            let Ok(endpoint) = endpoints.Item(i) else { continue };
            let same = endpoint
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| store.GetValue(&PKEY_DEVICE_CONTAINER_ID))
                .and_then(|value| PropVariantToGUID(&value))
                .is_ok_and(|g| containers.contains(&g.to_u128()));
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
        Ok((done, filters.len()))
    });
    super::exit_log(&format!("bluetooth: {} -> {}", if connect { "connect" } else { "disconnect" }, match &out {
        Ok((done, filters)) => format!("{done} of {filters} audio filters took it"),
        Err(e) => format!("error {e}"),
    }));
    match out? {
        (0, _) => Err("The headphones did not answer. Check they are on and in range, then try again.".into()),
        (done, _) => Ok(done),
    }
}
