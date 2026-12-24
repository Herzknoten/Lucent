//! System telemetry sampler (1 Hz) + radio / hotspot / keyboard-layout controls.

use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::NetworkOperators::{
    NetworkOperatorTetheringManager, TetheringOperationStatus, TetheringOperationalState,
};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, WPARAM};
use windows::Win32::Globalization::{GetLocaleInfoW, LOCALE_SISO639LANGNAME2, LOCALE_SNATIVEDISPLAYNAME};
use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    GetAdaptersAddresses, GetBestInterface, GetIfTable2, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211,
    IP_ADAPTER_ADDRESSES_LH, MIB_IF_TABLE2,
};
use windows::Win32::Networking::WinSock::AF_UNSPEC;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, GetKeyboardLayoutList, HKL};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetClassNameW, GetGUIThreadInfo, GetWindowThreadProcessId, PostMessageW, GUITHREADINFO, WM_INPUTLANGCHANGEREQUEST,
};
use windows::core::w;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Performance::{
    PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::core::PCWSTR;

use super::{from_wide, sentinel};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RadioStatus {
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    pub hotspot: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySample {
    pub ts: i64,
    pub cpu_percent: f64,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    pub ram_percent: f64,
    pub cpu_temp_c: Option<f64>,
    pub net_up_bps: f64,
    pub net_down_bps: f64,
    pub has_battery: bool,
    pub battery_percent: Option<u8>,
    /// The battery is filling. Not the same as `on_ac`: plugged in with a charge limit holding it is not charging.
    pub charging: bool,
    /// On mains power.
    pub on_ac: bool,
    pub disk_free_gb: f64,
    pub disk_total_gb: f64,
    pub keyboard_layout: String,
    pub radios: RadioStatus,
    /// "ethernet" | "wifi" | "disconnected", the interface carrying the default route.
    pub network_type: &'static str,
    /// Friendly adapter name ("Ethernet", "Wi-Fi 2"…) when connected.
    pub network_adapter: Option<String>,
    /// Busiest GPU engine, like Task Manager's GPU column (None without GPU counters).
    pub gpu_percent: Option<f64>,
    pub vram_used_gb: Option<f64>,
    pub vram_total_gb: Option<f64>,
    /// Windows is holding the processor back because of heat: the limit it reports in percent (0 = it names none).
    pub heat_limit: Option<f64>,
    /// Connected to Wi-Fi without internet: "signIn" (its web page wants a sign-in) or "noInternet".
    pub net_blocked: Option<&'static str>,
}

// ---------------------------------------------------------------------------------------------
// Active connection type (wired vs Wi-Fi)
// ---------------------------------------------------------------------------------------------

struct Adapter {
    index: u32,
    if_type: u32,
    up: bool,
    has_gateway: bool,
    name: String,
    description: String,
    ipv4: Option<std::net::Ipv4Addr>,
    gateway: Option<std::net::Ipv4Addr>,
    /// Receive link speed in bits per second (0 = unknown).
    link_bps: u64,
}

/// An IPv4 address out of a SOCKET_ADDRESS (None for IPv6 or a null pointer).
fn ipv4_of(sa: *const windows::Win32::Networking::WinSock::SOCKADDR) -> Option<std::net::Ipv4Addr> {
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
    if sa.is_null() {
        return None;
    }
    unsafe {
        if (*sa).sa_family != AF_INET {
            return None;
        }
        let v4 = &*(sa as *const SOCKADDR_IN);
        // S_addr is stored in network byte order: its in-memory bytes are the dotted quad.
        Some(std::net::Ipv4Addr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes()))
    }
}

fn adapters() -> Vec<Adapter> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_INCLUDE_GATEWAYS;
    let mut size: u32 = 16 * 1024;
    for _ in 0..3 {
        // u64 storage keeps the buffer aligned for IP_ADAPTER_ADDRESSES_LH.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let head = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        let err = unsafe { GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(head), &mut size) };
        if err == ERROR_BUFFER_OVERFLOW.0 {
            continue;
        }
        if err != 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut cur = head as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            let a = unsafe { &*cur };
            out.push(Adapter {
                index: unsafe { a.Anonymous1.Anonymous.IfIndex },
                if_type: a.IfType,
                up: a.OperStatus == IfOperStatusUp,
                has_gateway: !a.FirstGatewayAddress.is_null(),
                name: unsafe { a.FriendlyName.to_string() }.unwrap_or_default(),
                description: unsafe { a.Description.to_string() }.unwrap_or_default(),
                ipv4: {
                    let mut u = a.FirstUnicastAddress;
                    let mut found = None;
                    while !u.is_null() && found.is_none() {
                        let ua = unsafe { &*u };
                        found = ipv4_of(ua.Address.lpSockaddr);
                        u = ua.Next;
                    }
                    found
                },
                gateway: {
                    let mut g = a.FirstGatewayAddress;
                    let mut found = None;
                    while !g.is_null() && found.is_none() {
                        let ga = unsafe { &*g };
                        found = ipv4_of(ga.Address.lpSockaddr);
                        g = ga.Next;
                    }
                    found
                },
                link_bps: if a.ReceiveLinkSpeed == u64::MAX { 0 } else { a.ReceiveLinkSpeed },
            });
            cur = a.Next;
        }
        return out;
    }
    Vec::new()
}

fn kind_of(if_type: u32) -> Option<&'static str> {
    match if_type {
        IF_TYPE_ETHERNET_CSMACD => Some("ethernet"),
        IF_TYPE_IEEE80211 => Some("wifi"),
        _ => None,
    }
}

/// Pure decision: the default-route interface wins when it is Ethernet / Wi-Fi; behind a VPN or
/// another virtual interface, fall back to an up physical adapter with a gateway (wired first).
fn classify(best_index: Option<u32>, adapters: &[Adapter]) -> (&'static str, Option<String>) {
    if let Some(best) = best_index.and_then(|i| adapters.iter().find(|a| a.index == i && a.up)) {
        if let Some(kind) = kind_of(best.if_type) {
            return (kind, Some(best.name.clone()));
        }
    }
    if best_index.is_none() && !adapters.iter().any(|a| a.up && a.has_gateway) {
        return ("disconnected", None);
    }
    for wanted in [IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211] {
        if let Some(a) = adapters.iter().find(|a| a.up && a.has_gateway && a.if_type == wanted) {
            return (kind_of(wanted).unwrap_or("disconnected"), Some(a.name.clone()));
        }
    }
    ("disconnected", None)
}

/// What Windows knows of the connected Wi-Fi's internet (its own checks; asking sends nothing): "signIn", "noInternet",
/// or None when it has internet or there is no Wi-Fi.
pub fn wifi_access() -> Option<&'static str> {
    use windows::Networking::Connectivity::NetworkConnectivityLevel;
    let profiles = NetworkInformation::GetConnectionProfiles().ok()?;
    let mut found = None;
    for p in profiles {
        if !p.IsWlanConnectionProfile().unwrap_or(false) {
            continue;
        }
        match p.GetNetworkConnectivityLevel() {
            Ok(NetworkConnectivityLevel::InternetAccess) => return None,
            Ok(NetworkConnectivityLevel::ConstrainedInternetAccess) => found = Some("signIn"),
            Ok(NetworkConnectivityLevel::LocalAccess) => found = found.or(Some("noInternet")),
            _ => {}
        }
    }
    found
}

/// Pure: what the bar shows of `wifi_access`. A sign-in shows at once; « no internet » only on the third reading in a
/// row (every network reads like that for its first seconds, also after sleep).
fn blocked_shown(now: Option<&'static str>, streak: &mut u8) -> Option<&'static str> {
    *streak = if now == Some("noInternet") { streak.saturating_add(1) } else { 0 };
    now.filter(|n| *n != "noInternet" || *streak >= 3)
}

pub fn network_connection() -> (&'static str, Option<String>) {
    // Routing-table lookup for a public address: no packet is sent.
    let dest = u32::from_ne_bytes([8, 8, 8, 8]);
    let mut index = 0u32;
    let best = (unsafe { GetBestInterface(dest, &mut index) } == 0).then_some(index);
    classify(best, &adapters())
}

/// The Network panel's details for the adapter the default route uses (fetched when the panel opens).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkDetails {
    pub kind: String,
    pub adapter: Option<String>,
    pub description: Option<String>,
    pub ipv4: Option<String>,
    pub gateway: Option<String>,
    pub link_mbps: Option<f64>,
}

pub fn network_details() -> NetworkDetails {
    let dest = u32::from_ne_bytes([8, 8, 8, 8]);
    let mut index = 0u32;
    let best = (unsafe { GetBestInterface(dest, &mut index) } == 0).then_some(index);
    let list = adapters();
    let (kind, name) = classify(best, &list);
    let Some(a) = name.as_ref().and_then(|n| list.iter().find(|a| &a.name == n && a.up)) else {
        return NetworkDetails { kind: kind.into(), ..Default::default() };
    };
    NetworkDetails {
        kind: kind.into(),
        adapter: Some(a.name.clone()),
        description: (!a.description.is_empty()).then(|| a.description.clone()),
        ipv4: a.ipv4.map(|ip| ip.to_string()),
        gateway: a.gateway.map(|ip| ip.to_string()),
        link_mbps: (a.link_bps > 0).then(|| a.link_bps as f64 / 1e6),
    }
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

struct CpuMeter {
    last: Option<(u64, u64)>,
}

impl CpuMeter {
    fn sample(&mut self) -> f64 {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
            return 0.0;
        }
        let idle = ft_to_u64(idle);
        // Kernel time includes idle time.
        let total = ft_to_u64(kernel) + ft_to_u64(user);
        let pct = match self.last {
            Some((pi, pt)) if total > pt => {
                let dt = (total - pt) as f64;
                let di = idle.saturating_sub(pi) as f64;
                ((dt - di) / dt * 100.0).clamp(0.0, 100.0)
            }
            _ => 0.0,
        };
        self.last = Some((idle, total));
        pct
    }
}

struct NetMeter {
    last: Option<(Instant, u64, u64)>,
}

impl NetMeter {
    fn totals() -> Option<(u64, u64)> {
        unsafe {
            let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
            if GetIfTable2(&mut table).is_err() || table.is_null() {
                return None;
            }
            let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
            let (mut rx, mut tx) = (0u64, 0u64);
            for row in rows {
                let flags = row.InterfaceAndOperStatusFlags._bitfield;
                let hardware = flags & 0x01 != 0;
                let filter = flags & 0x02 != 0;
                // 24 = IF_TYPE_SOFTWARE_LOOPBACK
                if hardware && !filter && row.Type != 24 && row.OperStatus == IfOperStatusUp {
                    rx += row.InOctets;
                    tx += row.OutOctets;
                }
            }
            FreeMibTable(table as *const core::ffi::c_void);
            Some((rx, tx))
        }
    }

    /// (up bytes/s, down bytes/s)
    fn sample(&mut self) -> (f64, f64) {
        let Some((rx, tx)) = Self::totals() else { return (0.0, 0.0) };
        let now = Instant::now();
        let rates = match self.last {
            Some((at, prx, ptx)) => {
                let secs = now.duration_since(at).as_secs_f64().max(0.001);
                (tx.saturating_sub(ptx) as f64 / secs, rx.saturating_sub(prx) as f64 / secs)
            }
            None => (0.0, 0.0),
        };
        self.last = Some((now, rx, tx));
        rates
    }
}

pub(crate) fn memory() -> (f64, f64, f64) {
    let mut status = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    if unsafe { GlobalMemoryStatusEx(&mut status) }.is_err() {
        return (0.0, 0.0, 0.0);
    }
    let gb = 1024.0 * 1024.0 * 1024.0;
    let total = status.ullTotalPhys as f64 / gb;
    let used = (status.ullTotalPhys - status.ullAvailPhys) as f64 / gb;
    (used, total, status.dwMemoryLoad as f64)
}

/// (free GB, total GB) of the system drive.
pub fn disk() -> (f64, f64) {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let root = super::wide(&format!("{drive}\\"));
    let (mut free, mut total) = (0u64, 0u64);
    let ok = unsafe {
        GetDiskFreeSpaceExW(windows::core::PCWSTR(root.as_ptr()), Some(&mut free), Some(&mut total), None)
    };
    if ok.is_err() {
        return (0.0, 0.0);
    }
    let gb = 1024.0 * 1024.0 * 1024.0;
    (free as f64 / gb, total as f64 / gb)
}

/// Pure. The charging state to show, given what was shown and what Windows says now (build 214). Plugging in or
/// out shows at once. While plugged in, Windows' « charging » bit can lag or flap for a moment when a charge limit
/// starts or stops holding the battery, so bolt and plug swap only once the new reading has held for `HOLD` samples
/// in a row. `streak` counts the samples that disagreed with what is shown.
pub fn charging_shown(shown: (bool, bool), now: (bool, bool), streak: &mut u8) -> (bool, bool) {
    const HOLD: u8 = 3;
    let now = (now.0, now.0 && now.1);
    if now == shown || now.0 != shown.0 {
        *streak = 0;
        return now;
    }
    *streak += 1;
    if *streak >= HOLD {
        *streak = 0;
        return now;
    }
    shown
}

/// Battery present, percent, on mains power, charging (BatteryFlag 8). On mains and not charging is its own state:
/// a charge limit (Dell, the firmware or Windows' smart charging) holds the battery (Richard, 2026-12-21).
fn battery() -> (bool, Option<u8>, bool, bool) {
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        return (false, None, false, false);
    }
    // BatteryFlag 128 = no system battery, 255 = unknown.
    let has_battery = status.BatteryFlag != 128 && status.BatteryFlag != 255;
    let percent = if has_battery && status.BatteryLifePercent <= 100 { Some(status.BatteryLifePercent) } else { None };
    (has_battery, percent, status.ACLineStatus == 1, has_battery && status.BatteryFlag & 8 != 0)
}

/// One installed keyboard in the Keyboard tile's list.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyboardLayoutEntry {
    /// The HKL, handed back as is to `set_keyboard_layout`.
    pub hkl: i64,
    /// ISO 639-2 code, uppercased ("FRA"), as on the tile.
    pub code: String,
    /// The language in its own words ("Français (France)", "English (South Africa)").
    pub name: String,
    /// The foreground app types with it.
    pub active: bool,
}

fn locale_text(langid: u32, kind: u32) -> Option<String> {
    let mut buf = [0u16; 128];
    let len = unsafe { GetLocaleInfoW(langid, kind, Some(&mut buf)) };
    (len > 0).then(|| from_wide(&buf))
}

fn iso_code(hkl: HKL) -> String {
    let langid = (hkl.0 as usize & 0xFFFF) as u32;
    locale_text(langid, LOCALE_SISO639LANGNAME2).map(|s| s.to_uppercase()).unwrap_or_else(|| format!("{langid:04X}"))
}

/// The thread that takes the foreground app's typing, which holds its input language. Not always the thread owning the
/// top-level window (Richard, 2026-12-09: the tile did not follow a language switch):
///   * the window with keyboard focus can belong to another thread (GetGUIThreadInfo names it);
///   * a Store / UWP app's top window is ApplicationFrameHost's frame; the app types in its CoreWindow child.
fn input_thread(fg: HWND) -> u32 {
    unsafe {
        let mut thread = GetWindowThreadProcessId(fg, None);
        let mut class = [0u16; 64];
        let n = GetClassNameW(fg, &mut class).max(0) as usize;
        if String::from_utf16_lossy(&class[..n]) == "ApplicationFrameWindow" {
            if let Ok(core) = FindWindowExW(Some(fg), None, windows::core::w!("Windows.UI.Core.CoreWindow"), None) {
                if !core.is_invalid() {
                    thread = GetWindowThreadProcessId(core, None);
                }
            }
        }
        let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(thread, &mut gui).is_ok() && !gui.hwndFocus.is_invalid() {
            let focus_thread = GetWindowThreadProcessId(gui.hwndFocus, None);
            if focus_thread != 0 {
                thread = focus_thread;
            }
        }
        thread
    }
}

/// The window the user types in: the foreground window as Windows has it right now, unless it is one of Herzbar's own
/// (a click on the bar), then the last one that was not. Read at the moment, not from the foreground hook's store:
/// on 2.1.5-40..42 the stored window could be stale after Alt+Tab into WeChat (Richard, 2026-12-09), and a stale or
/// closed window has no thread, which made GetKeyboardLayout(0) answer with Herzbar's own keyboard: ENG.
fn typing_window() -> HWND {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let now = unsafe { GetForegroundWindow() };
    let ours = |h: HWND| super::apps_enum::window_pid(h) == std::process::id();
    if !now.is_invalid() && !ours(now) {
        return now;
    }
    HWND(sentinel::last_external_foreground() as *mut core::ffi::c_void)
}

/// The typing window's keyboard; None when there is no such window or its thread is gone (never Herzbar's own).
fn foreground_hkl() -> Option<HKL> {
    let fg = typing_window();
    if fg.is_invalid() {
        return None;
    }
    let thread = input_thread(fg);
    (thread != 0).then(|| unsafe { GetKeyboardLayout(thread) })
}

fn foreground_layout() -> HKL {
    foreground_hkl().unwrap_or_default()
}

fn installed_layouts() -> Vec<HKL> {
    unsafe {
        let mut list = vec![HKL::default(); GetKeyboardLayoutList(None).max(0) as usize];
        let got = GetKeyboardLayoutList(Some(&mut list)).max(0) as usize;
        list.truncate(got);
        list
    }
}

/// What the Keyboard tile shows for the foreground window's input language: Windows' own short marks for the CJK
/// languages, following the IME's mode (中 / 英 for Chinese, あ / A for Japanese, 한 / A for Korean: Richard,
/// 2026-12-09, « instead of ZHO show 中 »), else the ISO 639-2 code ("ENG", "FRA"). The mode is a mirror of Windows'
/// IME's own answer (WM_IME_CONTROL to its IME window), read on the events the sentinel watches.
pub fn keyboard_layout() -> String {
    let Some(hkl) = foreground_hkl() else {
        // Nothing to read (no window, or it closed): keep what the tile shows.
        let last = sentinel::keyboard_label_cached();
        return if last.is_empty() { "–".into() } else { last };
    };
    let langid = (hkl.0 as usize & 0xFFFF) as u16;
    // Asked fresh every time, never cached or guessed (Richard, 2026-12-09: « there should be a way to read it in the
    // backend »): two 30 ms-capped messages to the app's IME window, only on events (sentinel.rs).
    let fg = typing_window();
    let native = if cjk(langid) && !fg.is_invalid() { ime_native_mode(fg) } else { None };
    layout_label(langid, native).unwrap_or_else(|| iso_code(hkl))
}

/// One line for the diagnostics log: the window read, its input thread and HKL, and the label shown.
pub fn keyboard_probe(label: &str) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let fg = typing_window();
    let thread = if fg.is_invalid() { 0 } else { input_thread(fg) };
    let hkl = foreground_hkl().map(|h| h.0 as usize).unwrap_or(0);
    let line = format!(
        "{} read hwnd={:#x} thread={thread} hkl={hkl:#x} label={label} | GetForegroundWindow={:#x} stored={:#x}",
        chrono::Utc::now().format("%H:%M:%S"),
        fg.0 as usize,
        unsafe { GetForegroundWindow() }.0 as usize,
        sentinel::last_external_foreground() as usize,
    );
    // The last read, for checking from outside without a bug report (overwritten each time, one line).
    let _ = std::fs::write(std::env::temp_dir().join("lucent-keyboard-probe.txt"), &line);
    line
}

/// Primary language of a LANGID: Chinese, Japanese, Korean.
fn cjk(langid: u16) -> bool {
    matches!(langid & 0x3FF, 0x04 | 0x11 | 0x12)
}

/// The CJK marks; `native`: the IME types the language's own script (Some(false): it is in its English / Latin mode,
/// None: unknown, shown as native). Other languages: None, the ISO code is used.
pub fn layout_label(langid: u16, native: Option<bool>) -> Option<String> {
    let on = native.unwrap_or(true);
    let mark = match langid & 0x3FF {
        0x04 => if on { "中" } else { "英" },
        0x11 => if on { "あ" } else { "A" },
        0x12 => if on { "한" } else { "A" },
        _ => return None,
    };
    Some(mark.to_string())
}

/// The IME's mode in the window with keyboard focus, asked the way Windows' own indicator does (the IME window's
/// WM_IME_CONTROL): closed or not in native mode = typing Latin. 30 ms at most, never waits on a hung app.
fn ime_native_mode(fg: HWND) -> Option<bool> {
    use windows::Win32::UI::Input::Ime::ImmGetDefaultIMEWnd;
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, SMTO_ABORTIFHUNG};
    const WM_IME_CONTROL: u32 = 0x0283;
    const IMC_GETCONVERSIONMODE: usize = 0x0001;
    const IMC_GETOPENSTATUS: usize = 0x0005;
    const IME_CMODE_NATIVE: usize = 0x0001;
    unsafe {
        let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let focus = if GetGUIThreadInfo(input_thread(fg), &mut gui).is_ok() && !gui.hwndFocus.is_invalid() { gui.hwndFocus } else { fg };
        let ime = ImmGetDefaultIMEWnd(focus);
        if ime.is_invalid() {
            return None;
        }
        let ask = |what: usize| -> Option<usize> {
            let mut out = 0usize;
            let ok = SendMessageTimeoutW(ime, WM_IME_CONTROL, WPARAM(what), LPARAM(0), SMTO_ABORTIFHUNG, 30, Some(&mut out));
            (ok.0 != 0).then_some(out)
        };
        if ask(IMC_GETOPENSTATUS)? == 0 {
            return Some(false);
        }
        Some(ask(IMC_GETCONVERSIONMODE)? & IME_CMODE_NATIVE != 0)
    }
}

/// Installed keyboards in Windows' order. shortcut: a row names the language only, so two layouts of one language look
/// alike; read the layout's « Layout Display Name » from the registry if someone installs both.
pub fn keyboard_layouts() -> Vec<KeyboardLayoutEntry> {
    let current = foreground_layout();
    installed_layouts()
        .into_iter()
        .map(|hkl| {
            let langid = (hkl.0 as usize & 0xFFFF) as u32;
            let name = locale_text(langid, LOCALE_SNATIVEDISPLAYNAME).map(|n| {
                let mut chars = n.chars();
                chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
            });
            KeyboardLayoutEntry { hkl: hkl.0 as isize as i64, code: iso_code(hkl), name: name.unwrap_or_else(|| iso_code(hkl)), active: hkl == current }
        })
        .collect()
}

/// Switch the foreground app to an installed keyboard the user picked (every app, while Windows keeps one input
/// language for all). Only a keyboard Windows lists is posted.
pub fn set_keyboard_layout(hkl: i64) -> Result<(), String> {
    let hkl = installed_layouts().into_iter().find(|h| h.0 as isize as i64 == hkl).ok_or_else(|| "this keyboard is not installed".to_string())?;
    let fg = typing_window();
    if fg.is_invalid() {
        return Err("no foreground window to switch".into());
    }
    // The window with keyboard focus too: an app whose typing thread is not its top window's (Qt and Chromium based
    // apps such as WeChat can be) switched only the top thread, so the box you type in stayed on the old keyboard.
    let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    let focus = unsafe { GetGUIThreadInfo(input_thread(fg), &mut gui) }.is_ok().then_some(gui.hwndFocus).filter(|h| !h.is_invalid() && *h != fg);
    unsafe { PostMessageW(Some(fg), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(hkl.0 as isize)) }.map_err(|e| e.to_string())?;
    if let Some(focus) = focus {
        let _ = unsafe { PostMessageW(Some(focus), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(hkl.0 as isize)) };
    }
    sentinel::keyboard_nudge();
    Ok(())
}

/// One temperature reading of the system monitor: an ACPI thermal zone or a drive.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TempReading {
    pub name: String,
    pub celsius: f64,
}

/// Every thermal zone in °C, hottest first. Per zone the tenths-of-kelvin reading, else the whole-kelvin one
/// (older builds have only that); readings outside -20..150 °C are sensor garbage. The name is the firmware's
/// own (`\_TZ.THM0` becomes `THM0`): Windows does not say what a zone measures.
fn zone_temps(tenths: &[(String, f64)], kelvin: &[(String, f64)]) -> Vec<TempReading> {
    let precise = |zone: &str| tenths.iter().any(|(z, t)| z == zone && *t > 0.0);
    let mut out: Vec<TempReading> = tenths
        .iter()
        .filter(|(_, t)| *t > 0.0)
        .map(|(z, t)| (z, t / 10.0))
        .chain(kelvin.iter().filter(|(z, k)| *k > 0.0 && !precise(z)).map(|(z, k)| (z, *k)))
        .map(|(z, k)| TempReading { name: z.rsplit(['.', '\\']).next().unwrap_or(z).to_string(), celsius: k - 273.15 })
        .filter(|r| (-20.0..150.0).contains(&r.celsius))
        .collect();
    out.sort_by(|a, b| b.celsius.total_cmp(&a.celsius));
    out
}

/// Hottest thermal zone in °C (CPU temperature tile).
#[cfg(test)]
fn hottest_zone(tenths: &[(String, f64)], kelvin: &[(String, f64)]) -> Option<f64> {
    zone_temps(tenths, kelvin).first().map(|r| r.celsius)
}

/// What the drive itself reports (°C), asked through the volume with no access rights, so no elevation.
/// None when the drive or its driver has no temperature to give.
fn drive_temp(letter: char) -> Option<f64> {
    use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows::Win32::System::Ioctl::{PropertyStandardQuery, StorageDeviceTemperatureProperty, IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_PROPERTY_QUERY, STORAGE_TEMPERATURE_DATA_DESCRIPTOR};
    use windows::Win32::System::IO::DeviceIoControl;
    let path = super::wide(&format!("\\\\.\\{letter}:"));
    unsafe {
        let handle = CreateFileW(PCWSTR(path.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None).ok()?;
        let query = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceTemperatureProperty, QueryType: PropertyStandardQuery, ..Default::default() };
        let mut out = STORAGE_TEMPERATURE_DATA_DESCRIPTOR::default();
        let mut returned = 0u32;
        let ok = DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&query as *const _ as *const _),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(&mut out as *mut _ as *mut _),
            size_of::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>() as u32,
            Some(&mut returned),
            None,
        );
        let _ = windows::Win32::Foundation::CloseHandle(handle);
        // ERROR_MORE_DATA (a drive with several sensors) still fills the first one.
        if ok.is_err() && (returned as usize) < size_of::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>() {
            return None;
        }
        drive_reading(out.InfoCount, out.TemperatureInfo[0].Temperature)
    }
}

/// A drive's first sensor in °C; no sensor, or a value no drive runs at, is no reading.
fn drive_reading(sensors: u16, celsius: i16) -> Option<f64> {
    (sensors > 0 && (1..=120).contains(&celsius)).then_some(celsius as f64)
}

// ---------------------------------------------------------------------------------------------
// Radios & hotspot (WinRT)
// ---------------------------------------------------------------------------------------------

fn radio_states() -> (Option<bool>, Option<bool>) {
    let mut wifi = None;
    let mut bluetooth = None;
    if let Ok(radios) = Radio::GetRadiosAsync().and_then(|op| op.join()) {
        for radio in radios {
            let on = radio.State().map(|s| s == RadioState::On).unwrap_or(false);
            match radio.Kind() {
                Ok(RadioKind::WiFi) => wifi = Some(wifi.unwrap_or(false) || on),
                Ok(RadioKind::Bluetooth) => bluetooth = Some(bluetooth.unwrap_or(false) || on),
                _ => {}
            }
        }
    }
    (wifi, bluetooth)
}

fn tethering_manager() -> Option<NetworkOperatorTetheringManager> {
    let profile = NetworkInformation::GetInternetConnectionProfile().ok()?;
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).ok()
}

fn hotspot_state() -> Option<bool> {
    let manager = tethering_manager()?;
    manager.TetheringOperationalState().ok().map(|s| s == TetheringOperationalState::On)
}

/// `kind`: "wifi" | "bluetooth". Must run on a thread with COM initialised (MTA).
pub fn set_radio(kind: &str, on: bool) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let wanted = match kind {
        "wifi" => RadioKind::WiFi,
        "bluetooth" => RadioKind::Bluetooth,
        _ => return Err(format!("unknown radio '{kind}'")),
    };
    let access = Radio::RequestAccessAsync().and_then(|op| op.join()).map_err(|e| e.to_string())?;
    if access != RadioAccessStatus::Allowed {
        return Err("Windows denied radio access (check Settings › Privacy › Radios)".into());
    }
    let radios = Radio::GetRadiosAsync().and_then(|op| op.join()).map_err(|e| e.to_string())?;
    let mut found = false;
    for radio in radios {
        if radio.Kind().map(|k| k == wanted).unwrap_or(false) {
            found = true;
            let target = if on { RadioState::On } else { RadioState::Off };
            let status = radio.SetStateAsync(target).and_then(|op| op.join()).map_err(|e| e.to_string())?;
            if status != RadioAccessStatus::Allowed {
                return Err("Windows refused to change the radio state".into());
            }
        }
    }
    if found { Ok(()) } else { Err(format!("no {kind} radio found")) }
}

pub fn set_hotspot(on: bool) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let manager = tethering_manager().ok_or("no internet connection profile to share")?;
    let op = if on { manager.StartTetheringAsync() } else { manager.StopTetheringAsync() };
    let result = op.and_then(|o| o.join()).map_err(|e| e.to_string())?;
    let status = result.Status().map_err(|e| e.to_string())?;
    if status == TetheringOperationStatus::Success {
        Ok(())
    } else {
        let message = result.AdditionalErrorMessage().map(|m| m.to_string()).unwrap_or_default();
        Err(if message.is_empty() { format!("hotspot operation failed ({})", status.0) } else { message })
    }
}

/// Dock slid away (fullscreen app or auto-hide): nobody sees the hardware tiles.
static DOCK_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static THREAD: once_cell::sync::OnceCell<std::thread::Thread> = once_cell::sync::OnceCell::new();
const VISIBLE_EVERY: Duration = Duration::from_secs(1);
const HISTORY_EVERY: Duration = Duration::from_secs(10);

/// Two samples are at least this far apart, however often the thread is woken: rates over a few milliseconds are noise.
const MIN_GAP: Duration = Duration::from_millis(250);
/// The whole history is one row (150-200 KB): saved this often and at exit.
const SAVE_EVERY: Duration = Duration::from_secs(15 * 60);

/// The metrics every graph can show over time (names shared with the UI's `metricHistory`). `first`: the rates have no
/// earlier sample to compare with yet, so their 0 is not a reading.
fn record_history(s: &TelemetrySample, first: bool) {
    use crate::history::record;
    record("ram", s.ram_percent);
    if !first {
        record("cpu", s.cpu_percent);
        record("net_up", s.net_up_bps);
        record("net_down", s.net_down_bps);
    }
    if let Some(v) = s.gpu_percent {
        record("gpu", v);
    }
    if let Some(v) = s.cpu_temp_c {
        record("temp", v);
    }
    if let (true, Some(v)) = (s.has_battery, s.battery_percent) {
        record("battery", f64::from(v));
    }
}
const HIDDEN_EVERY: Duration = Duration::from_secs(5);
/// « Mode économie »: one sample every 2 s while the dock is shown.
const ECO_EVERY: Duration = Duration::from_secs(2);

/// Windows whose page shows live telemetry right now (`set_demand`). Nobody: the thread sleeps.
static DEMAND: Lazy<Mutex<Vec<String>>> = Lazy::new(|| Mutex::new(Vec::new()));

/// Pure: does `label` asking for telemetry end the slow, history-only rate (or a thread without any demand)?
fn demand_wakes(demand: &[String], label: &str, wanted: bool) -> bool {
    wanted && (demand.is_empty() || (label != "history" && demand.iter().all(|l| l == "history")))
}

/// A window started or stopped showing telemetry (hardware tile, Quick Toggles, Windows menu,
/// system monitor). With no window left only the history samples, every 10 s; the first window gets a sample at once.
pub fn set_demand(label: &str, wanted: bool) {
    let wake = {
        let mut demand = DEMAND.lock();
        let wake = demand_wakes(&demand, label, wanted);
        demand.retain(|l| l != label);
        if wanted {
            demand.push(label.to_string());
        }
        wake
    };
    if wake {
        if let Some(thread) = THREAD.get() {
            thread.unpark();
        }
    }
}

/// Windows showing a GPU reading right now (the GPU tile, the system monitor): the GPU counters are collected every
/// sample only while one does.
static GPU_DEMAND: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());

pub fn set_gpu_demand(label: &str, wanted: bool) {
    let first = {
        let mut d = GPU_DEMAND.lock();
        let first = wanted && d.is_empty();
        d.retain(|l| l != label);
        if wanted {
            d.push(label.to_string());
        }
        first
    };
    if first {
        if let Some(thread) = THREAD.get() {
            thread.unpark();
        }
    }
}

/// Collect the costly GPU counters this sample? Always while shown, at every history-only sample (10 s apart), and
/// otherwise every 10th sample, so the long GPU history keeps its points.
pub fn gpu_due(shown: bool, history_only: bool, tick: u64) -> bool {
    shown || history_only || tick % 10 == 0
}

/// One sample every 5 s instead of every second while the dock is away, and a fresh one the moment
/// it comes back (the PDH GPU query, WMI and the radios are the costly parts of a sample).
pub fn set_dock_hidden(hidden: bool) {
    use std::sync::atomic::Ordering;
    if DOCK_HIDDEN.swap(hidden, Ordering::SeqCst) && !hidden {
        if let Some(thread) = THREAD.get() {
            thread.unpark();
        }
    }
}

/// Somebody is back in front of the PC: a fresh sample at once. (Leaving only makes the next wait longer.)
pub fn presence_changed() {
    if !super::presence::away() {
        if let Some(thread) = THREAD.get() {
            thread.unpark();
        }
    }
}

pub fn start(app: AppHandle) {
    std::thread::Builder::new()
        .name("lucent-telemetry".into())
        .spawn(move || {
            let _ = THREAD.set(std::thread::current());
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let mut cpu = CpuMeter { last: None };
            let mut net = NetMeter { last: None };
            let mut radios = RadioStatus::default();
            let mut radios_due = true;
            let mut saved_at = Instant::now();
            let mut connection: (&'static str, Option<String>) = ("disconnected", None);
            let mut disk_cache = (0.0, 0.0);
            let mut pdh: Option<Pdh> = None;
            let gpu = gpu_adapter();
            let mut tick: u64 = 0;
            let mut power_shown = (false, false);
            let mut power_streak = 0u8;
            let mut heat: Option<f64> = None;
            let mut heat_streak = 0u8;
            let mut blocked: Option<&'static str> = None;
            let mut blocked_streak = 0u8;
            let mut alerts = Alerts::default();
            loop {
                let sampled_at = Instant::now();
                // A query opened just now has no earlier collection: its rates (GPU, cores) would cover the
                // microseconds since `open`. They wait for the next sample.
                let fresh = pdh.is_none() && tick % 60 == 0;
                if fresh {
                    pdh = Pdh::open();
                }
                let history_only = DEMAND.lock().iter().all(|l| l == "history");
                let with_gpu = !fresh && gpu_due(!GPU_DEMAND.lock().is_empty(), history_only, tick);
                let (gpu_percent, vram_used, cores, zones) = pdh.as_ref().map(|p| p.sample(with_gpu, gpu.as_ref().is_some_and(|g| g.2))).unwrap_or_default();
                let temp = zones.first().map(|z| z.celsius);
                let was_hot = heat.is_some();
                heat = heat_shown(heat, pdh.as_ref().and_then(|p| p.heat_limit()), &mut heat_streak);
                if was_hot != heat.is_some() {
                    let temp = temp.map_or("no temperature".to_string(), |t| format!("{t:.0} °C"));
                    crate::win32::exit_log(&match heat {
                        Some(limit) => format!("heat: Windows limits the processor (limit {limit:.0} %, {temp})"),
                        None => format!("heat: limit lifted ({temp})"),
                    });
                }
                *CORES.lock() = if fresh { Vec::new() } else { cores };
                *ZONES.lock() = zones;
                // Wildcard counters list the instances alive when added: rebuild now and then so GPU engines of apps
                // started later are counted. After this sample, so the next one has a whole interval to compare.
                if tick % 60 == 0 && !fresh {
                    pdh = Pdh::open();
                }
                // Radios and hotspot only show in a broadcast sample; the first one after a pause reads them.
                if history_only {
                    radios_due = true;
                } else if radios_due || tick % 5 == 0 {
                    radios_due = false;
                    let (wifi, bluetooth) = radio_states();
                    radios = RadioStatus { wifi, bluetooth, hotspot: hotspot_state() };
                }
                if tick % 2 == 0 {
                    connection = network_connection();
                }
                if tick % 5 == 0 {
                    let shown = blocked_shown(if connection.0 == "wifi" { wifi_access() } else { None }, &mut blocked_streak);
                    if shown != blocked {
                        crate::win32::exit_log(&format!("wifi: Windows says {}", shown.unwrap_or("online or not connected")));
                    }
                    blocked = shown;
                }
                if tick % 30 == 0 {
                    disk_cache = disk();
                }
                let (ram_used, ram_total, ram_pct) = memory();
                let (up, down) = net.sample();
                let (has_battery, battery_percent, on_ac_now, charging_now) = battery();
                power_shown = charging_shown(power_shown, (on_ac_now, charging_now), &mut power_streak);
                let (on_ac, charging) = power_shown;
                let sample = TelemetrySample {
                    ts: chrono::Utc::now().timestamp_millis(),
                    cpu_percent: cpu.sample(),
                    ram_used_gb: ram_used,
                    ram_total_gb: ram_total,
                    ram_percent: ram_pct,
                    cpu_temp_c: temp,
                    net_up_bps: up,
                    net_down_bps: down,
                    has_battery,
                    battery_percent,
                    charging,
                    on_ac,
                    disk_free_gb: disk_cache.0,
                    disk_total_gb: disk_cache.1,
                    keyboard_layout: sentinel::keyboard_label(),
                    radios: radios.clone(),
                    network_type: connection.0,
                    network_adapter: connection.1.clone(),
                    gpu_percent,
                    vram_used_gb: vram_used.map(|b| b / GIB),
                    vram_total_gb: gpu.as_ref().map(|g| g.1 / GIB),
                    heat_limit: heat,
                    net_blocked: blocked,
                };
                // Perf: history-only samples (every 10 s, no tile showing telemetry) are recorded, not broadcast.
                // (A window that came during this sample woke the thread: its own sample follows at once.)
                if !history_only {
                    let _ = app.emit("telemetry:sample", &sample);
                }
                record_history(&sample, tick == 0);
                alerts.step(&app, &sample);
                if saved_at.elapsed() >= SAVE_EVERY {
                    saved_at = Instant::now();
                    crate::history::save(&app.state::<crate::AppState>().db);
                }
                tick += 1;
                let hidden = DOCK_HIDDEN.load(std::sync::atomic::Ordering::SeqCst);
                // Only the history wants samples (no tile shows telemetry): one every 10 s is plenty for its ranges.
                let history_only = DEMAND.lock().iter().all(|l| l == "history");
                // Locked or dark: nobody reads the tiles either; the history and the alerts go on at that pace.
                std::thread::park_timeout(if history_only || super::presence::away() {
                    HISTORY_EVERY
                } else if hidden {
                    HIDDEN_EVERY
                } else if super::os::eco() {
                    ECO_EVERY
                } else {
                    VISIBLE_EVERY
                });
                std::thread::sleep(MIN_GAP.saturating_sub(sampled_at.elapsed()));
                // No tile shows telemetry: sleep until one does (`set_demand` unparks).
                while DEMAND.lock().is_empty() {
                    std::thread::park();
                }
            }
        })
        .expect("spawn telemetry thread");
}

// ---------------------------------------------------------------------------------------------
// GPU, per-core CPU, top memory apps, drives (system monitor flyout)
// ---------------------------------------------------------------------------------------------

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
/// PDH_FMT_NOCAP100: byte counters must not be clamped to 100.
const FMT_DOUBLE_NOCAP: PDH_FMT = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);
/// GetDriveTypeW: fixed disk.
const DRIVE_FIXED: u32 = 3;

static CORES: Lazy<Mutex<Vec<f64>>> = Lazy::new(|| Mutex::new(Vec::new()));
static ZONES: Lazy<Mutex<Vec<TempReading>>> = Lazy::new(|| Mutex::new(Vec::new()));
/// Load per adapter from the last GPU collection, keyed by the LUID as the counters write it (lower case).
static GPU_LOADS: Lazy<Mutex<std::collections::HashMap<String, f64>>> = Lazy::new(|| Mutex::new(std::collections::HashMap::new()));

/// PDH queries owned by the telemetry thread (rate counters need the previous sample). Two of them (perf,
/// 2026-12-09): the GPU engine wildcard has hundreds of instances and made every 1 Hz collection costly, so it has its
/// own query, collected only when `gpu_due` says so.
struct Pdh {
    query: PDH_HQUERY,
    gpu_query: PDH_HQUERY,
    gpu: Option<PDH_HCOUNTER>,
    vram: Option<PDH_HCOUNTER>,
    /// Shared (system) memory the GPU uses: what an integrated GPU mostly lives on.
    vram_shared: Option<PDH_HCOUNTER>,
    cores: Option<PDH_HCOUNTER>,
    /// Thermal zones in tenths of a kelvin / whole kelvins. Same data as the WMI perf class it replaces,
    /// without a cross-process WmiPrvSE query every 2 s.
    zone_tenths: Option<PDH_HCOUNTER>,
    zone_kelvin: Option<PDH_HCOUNTER>,
    /// How far each zone holds its devices back (100 = not at all), and why (bit 1 heat, bit 2 electrical current).
    zone_limit: Option<PDH_HCOUNTER>,
    zone_reasons: Option<PDH_HCOUNTER>,
}

impl Pdh {
    fn open() -> Option<Pdh> {
        unsafe {
            let mut query = PDH_HQUERY(std::ptr::null_mut());
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut gpu_query = PDH_HQUERY(std::ptr::null_mut());
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut gpu_query) != 0 {
                let _ = PdhCloseQuery(query);
                return None;
            }
            let add = |q: PDH_HQUERY, path: PCWSTR| {
                let mut counter = PDH_HCOUNTER(std::ptr::null_mut());
                (PdhAddEnglishCounterW(q, path, 0, &mut counter) == 0).then_some(counter)
            };
            let pdh = Pdh {
                gpu: add(gpu_query, w!("\\GPU Engine(*)\\Utilization Percentage")),
                vram: add(gpu_query, w!("\\GPU Adapter Memory(*)\\Dedicated Usage")),
                vram_shared: add(gpu_query, w!("\\GPU Adapter Memory(*)\\Shared Usage")),
                cores: add(query, w!("\\Processor(*)\\% Processor Time")),
                zone_tenths: add(query, w!("\\Thermal Zone Information(*)\\High Precision Temperature")),
                zone_kelvin: add(query, w!("\\Thermal Zone Information(*)\\Temperature")),
                zone_limit: add(query, w!("\\Thermal Zone Information(*)\\% Passive Limit")),
                zone_reasons: add(query, w!("\\Thermal Zone Information(*)\\Throttle Reasons")),
                query,
                gpu_query,
            };
            let _ = PdhCollectQueryData(query);
            let _ = PdhCollectQueryData(gpu_query);
            Some(pdh)
        }
    }

    /// (GPU %, dedicated VRAM bytes in use, per-core %, thermal zones in °C hottest first).
    /// `with_gpu`: also collect the GPU query (else GPU % and VRAM are None for this sample).
    /// `integrated`: the GPU memory is dedicated + shared use (Task Manager's « GPU memory »), else dedicated only.
    fn sample(&self, with_gpu: bool, integrated: bool) -> (Option<f64>, Option<f64>, Vec<f64>, Vec<TempReading>) {
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return (None, None, Vec::new(), Vec::new());
        }
        let gpu_ok = with_gpu && unsafe { PdhCollectQueryData(self.gpu_query) } == 0;
        let gpu = self.gpu.filter(|_| gpu_ok).map(|c| pdh_array(c, PDH_FMT_DOUBLE)).filter(|v| !v.is_empty()).map(|v| {
            *GPU_LOADS.lock() = gpu_loads(&v);
            gpu_busy(&v)
        });
        let read = |c: Option<PDH_HCOUNTER>| c.filter(|_| gpu_ok).map(|c| pdh_array(c, FMT_DOUBLE_NOCAP));
        let vram = read(self.vram).and_then(|dedicated| adapter_memory(dedicated, if integrated { read(self.vram_shared).unwrap_or_default() } else { Vec::new() }));
        let cores = self.cores.map(|c| per_core(pdh_array(c, PDH_FMT_DOUBLE))).unwrap_or_default();
        let zones = |c: Option<PDH_HCOUNTER>| c.map(|c| pdh_array(c, FMT_DOUBLE_NOCAP)).unwrap_or_default();
        let temps = zone_temps(&zones(self.zone_tenths), &zones(self.zone_kelvin));
        (gpu, vram, cores, temps)
    }

    /// The heat limit in the values `sample` just collected. The first reading is logged once per start, so a PC that
    /// reports no limit at all can be told from one that is simply cool.
    fn heat_limit(&self) -> Option<f64> {
        static LOGGED: std::sync::Once = std::sync::Once::new();
        let read = |c: Option<PDH_HCOUNTER>| c.map(|c| pdh_array(c, FMT_DOUBLE_NOCAP)).unwrap_or_default();
        let (limits, reasons) = (read(self.zone_limit), read(self.zone_reasons));
        LOGGED.call_once(|| {
            let list = |v: &[(String, f64)]| v.iter().map(|(n, x)| format!("{n}={x:.0}")).collect::<Vec<_>>().join(" ");
            crate::win32::exit_log(&format!("heat: zone limits [{}] reasons [{}]", list(&limits), list(&reasons)));
        });
        heat_limit(&limits, &reasons)
    }
}

/// Pure. The tightest limit a thermal zone puts on its devices because of heat, in percent (0 when none is named).
/// With the reasons counter only zones that say « heat » count; without it, any limit from 1 to 99.
fn heat_limit(limits: &[(String, f64)], reasons: &[(String, f64)]) -> Option<f64> {
    let limit_of = |zone: &str| limits.iter().find(|(n, _)| n == zone).map(|(_, v)| *v);
    let hot = |v: f64| v > 0.0 && (v as u32) & 1 == 1;
    let found: Vec<f64> = if reasons.is_empty() {
        limits.iter().map(|(_, v)| *v).filter(|v| (1.0..100.0).contains(v)).collect()
    } else {
        // A zone at 100 % holds nothing back, whatever reason it still names.
        reasons.iter().filter(|(_, r)| hot(*r)).map(|(n, _)| limit_of(n).unwrap_or(0.0)).filter(|v| *v < 100.0).collect()
    };
    found.into_iter().reduce(f64::min)
}

/// Pure. The mark changes only after three samples in a row agree, so a limit that comes and goes does not flicker.
fn heat_shown(shown: Option<f64>, now: Option<f64>, streak: &mut u8) -> Option<f64> {
    if shown.is_some() == now.is_some() {
        *streak = 0;
        return now;
    }
    *streak += 1;
    if *streak < 3 {
        return shown;
    }
    *streak = 0;
    now
}

impl Drop for Pdh {
    fn drop(&mut self) {
        unsafe {
            let _ = PdhCloseQuery(self.query);
            let _ = PdhCloseQuery(self.gpu_query);
        }
    }
}

/// Every instance of a (wildcard) counter as (instance name, value).
fn pdh_array(counter: PDH_HCOUNTER, format: PDH_FMT) -> Vec<(String, f64)> {
    unsafe {
        let (mut size, mut count) = (0u32, 0u32);
        if PdhGetFormattedCounterArrayW(counter, format, &mut size, &mut count, None) != PDH_MORE_DATA || size == 0 {
            return Vec::new();
        }
        // u64 storage keeps the item array aligned.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        if PdhGetFormattedCounterArrayW(counter, format, &mut size, &mut count, Some(items)) != 0 {
            return Vec::new();
        }
        std::slice::from_raw_parts(items, count as usize)
            .iter()
            // PDH_CSTATUS_VALID_DATA (0) or PDH_CSTATUS_NEW_DATA (1)
            .filter(|i| i.FmtValue.CStatus <= 1)
            .map(|i| (i.szName.to_string().unwrap_or_default(), i.FmtValue.Anonymous.doubleValue))
            .collect()
    }
}

/// Task Manager's GPU figure: per engine, the sum over processes; then the busiest engine.
/// Instances look like `pid_1234_luid_0x0_0xD1C3_phys_0_eng_0_engtype_3D`.
fn gpu_busy(instances: &[(String, f64)]) -> f64 {
    let mut engines: std::collections::HashMap<&str, f64> = std::collections::HashMap::new();
    for (name, value) in instances {
        let engine = name.find("luid_").map_or(name.as_str(), |i| &name[i..]);
        *engines.entry(engine).or_default() += value;
    }
    engines.into_values().fold(0.0, f64::max).clamp(0.0, 100.0)
}

/// The adapter an engine instance belongs to: `luid_0x00000000_0x0000d1c3`, lower case.
fn instance_luid(name: &str) -> Option<String> {
    let rest = &name[name.find("luid_")?..];
    Some(rest[..rest.find("_phys_")?].to_ascii_lowercase())
}

/// `gpu_busy` for each adapter on its own (a laptop can have an integrated and a separate GPU).
fn gpu_loads(instances: &[(String, f64)]) -> std::collections::HashMap<String, f64> {
    let mut per: std::collections::HashMap<String, Vec<(String, f64)>> = std::collections::HashMap::new();
    for (name, value) in instances {
        if let Some(luid) = instance_luid(name) {
            per.entry(luid).or_default().push((name.clone(), *value));
        }
    }
    per.into_iter().map(|(luid, list)| (luid, gpu_busy(&list))).collect()
}

/// Pure. What the display driver says about its GPU: (°C, fan rpm). The raw temperature is in tenths of a degree and 0
/// means the driver does not fill it. A fan at 0 rpm is a stopped fan only if the driver names a top speed for it.
fn gpu_reading(tenths: u32, rpm: u32, max_rpm: u32) -> (Option<f64>, Option<u32>) {
    let celsius = (tenths > 0 && tenths < 1500).then(|| f64::from(tenths) / 10.0);
    let fan = ((rpm > 0 || max_rpm > 0) && rpm < 20_000).then_some(rpm);
    (celsius, fan)
}

/// Temperature and fan of one GPU from the graphics kernel (Task Manager's source), without elevation or any extra driver.
fn gpu_sensors(luid: windows::Win32::Foundation::LUID) -> (Option<f64>, Option<u32>) {
    use windows::Wdk::Graphics::Direct3D::{
        D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTER_PERFDATACAPS, D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter,
        D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo, KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_ADAPTERPERFDATA_CAPS,
    };
    unsafe {
        let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: luid, hAdapter: 0 };
        if D3DKMTOpenAdapterFromLuid(&mut open).is_err() {
            return (None, None);
        }
        let mut now = D3DKMT_ADAPTER_PERFDATA::default();
        let mut caps = D3DKMT_ADAPTER_PERFDATACAPS::default();
        let mut query = D3DKMT_QUERYADAPTERINFO {
            hAdapter: open.hAdapter,
            Type: KMTQAITYPE_ADAPTERPERFDATA,
            pPrivateDriverData: (&raw mut now).cast(),
            PrivateDriverDataSize: size_of::<D3DKMT_ADAPTER_PERFDATA>() as u32,
        };
        let read = D3DKMTQueryAdapterInfo(&mut query).is_ok();
        query.Type = KMTQAITYPE_ADAPTERPERFDATA_CAPS;
        query.pPrivateDriverData = (&raw mut caps).cast();
        query.PrivateDriverDataSize = size_of::<D3DKMT_ADAPTER_PERFDATACAPS>() as u32;
        let max_rpm = if D3DKMTQueryAdapterInfo(&mut query).is_ok() { caps.MaxFanRPM } else { 0 };
        let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: open.hAdapter });
        if read { gpu_reading(now.Temperature, now.FanRPM, max_rpm) } else { (None, None) }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuReading {
    pub name: String,
    /// 0..100, when this GPU ran anything in the last collection.
    pub load: Option<f64>,
    pub temp_c: Option<f64>,
    pub fan_rpm: Option<u32>,
}

/// Every real GPU with its load and, when its driver reports them, its temperature and fan.
fn gpus() -> Vec<GpuReading> {
    let loads = GPU_LOADS.lock().clone();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return out };
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            let luid = format!("luid_0x{:08x}_0x{:08x}", desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart);
            if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 || !seen.insert(luid.clone()) {
                continue;
            }
            let (temp_c, fan_rpm) = gpu_sensors(desc.AdapterLuid);
            out.push(GpuReading { name: from_wide(&desc.Description), load: loads.get(&luid).copied(), temp_c, fan_rpm });
        }
    }
    out
}

/// `\Processor(*)` instances "0", "1", … in core order; "_Total" dropped.
fn per_core(instances: Vec<(String, f64)>) -> Vec<f64> {
    let mut cores: Vec<(u32, f64)> = instances.into_iter().filter_map(|(n, v)| n.parse().ok().map(|i| (i, v.clamp(0.0, 100.0)))).collect();
    cores.sort_by_key(|c| c.0);
    cores.into_iter().map(|c| c.1).collect()
}

/// GPU memory in use for the busiest adapter instance: dedicated plus, for an integrated GPU, shared.
fn adapter_memory(dedicated: Vec<(String, f64)>, shared: Vec<(String, f64)>) -> Option<f64> {
    let mut per: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for (name, bytes) in dedicated.into_iter().chain(shared) {
        *per.entry(name).or_default() += bytes;
    }
    per.into_values().reduce(f64::max)
}

/// Below this much dedicated memory the adapter is an integrated GPU (a BIOS carve-out of 128 MB or so): its real
/// budget is shared system memory (2026-12-09: the Arc 140V read « 0 GB / 0.1 GB »).
const INTEGRATED_BELOW: f64 = 1024.0 * 1024.0 * 1024.0;

/// Adapter with the most dedicated memory: (name, bytes of GPU memory, integrated). An integrated GPU's bytes are
/// dedicated + shared, as Task Manager shows them. Software adapters skipped.
pub(crate) fn gpu_adapter() -> Option<(String, f64, bool)> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut best: Option<(String, f64, f64)> = None;
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            let bytes = desc.DedicatedVideoMemory as f64;
            if best.as_ref().is_none_or(|b| bytes > b.1) {
                best = Some((from_wide(&desc.Description), bytes, desc.SharedSystemMemory as f64));
            }
        }
        best.filter(|b| b.1 + b.2 > 0.0).map(|(name, dedicated, shared)| {
            let integrated = dedicated < INTEGRATED_BELOW;
            (name, if integrated { dedicated + shared } else { dedicated }, integrated)
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessMemory {
    /// Executable name without ".exe".
    pub name: String,
    /// Private working set, summed over every process of that name (Task Manager's "Memory").
    pub bytes: f64,
    pub processes: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveSpace {
    pub root: String,
    pub free_gb: f64,
    pub total_gb: f64,
    /// The drive's own sensor, when it has one.
    pub temp_c: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemDetails {
    pub cores: Vec<f64>,
    pub top_memory: Vec<ProcessMemory>,
    pub drives: Vec<DriveSpace>,
    pub gpu_name: Option<String>,
    /// Thermal zones, hottest first (drive temperatures ride on `drives`).
    pub temps: Vec<TempReading>,
    pub gpus: Vec<GpuReading>,
}

/// The lasting problems (`system_alerts`), stepped with every sample.
#[derive(Default)]
struct Alerts {
    cpu: super::system_alerts::Episode,
    memory: super::system_alerts::Episode,
    drives: std::collections::HashMap<String, super::system_alerts::Episode>,
    drives_at: i64,
    sent: std::collections::HashMap<String, i64>,
}

const DRIVES_EVERY_MS: i64 = 5 * 60_000;
const SEND_EVERY_MS: i64 = 60_000;

impl Alerts {
    fn step(&mut self, app: &AppHandle, s: &TelemetrySample) {
        let rule = app.state::<crate::AppState>().settings.read().automations.system_alerts.clone();
        if !rule.enabled {
            *self = Self::default();
            return;
        }
        let hold = (rule.minutes.clamp(0.5, 60.0) * 60_000.0) as i64;
        if let Some(temp) = s.cpu_temp_c {
            if let Some(since) = self.cpu.step(s.ts, temp >= rule.cpu_temp_c, temp < rule.cpu_temp_c - 5.0, hold) {
                self.send(app, s.ts, "cpu", since, temp, || s.heat_limit.map(|_| "slowed".to_string()));
            }
        }
        if let Some(since) = self.memory.step(s.ts, s.ram_percent >= rule.memory_percent, s.ram_percent < rule.memory_percent - 5.0, hold) {
            self.send(app, s.ts, "memory", since, s.ram_percent, || top_memory().first().map(|p| format!("{}|{:.1}", p.name, p.bytes / GIB)));
        }
        if s.ts - self.drives_at >= DRIVES_EVERY_MS {
            self.drives_at = s.ts;
            for d in drives(false) {
                let (full, room) = super::system_alerts::drive_state(d.free_gb, d.total_gb, rule.disk_free_gb);
                if let Some(since) = self.drives.entry(d.root.clone()).or_default().step(s.ts, full, room, 0) {
                    self.send(app, s.ts, &format!("disk {}", d.root), since, d.free_gb, || Some(format!("{:.0}", d.total_gb)));
                }
            }
        }
    }

    /// Once a minute while it lasts. `detail` is only worked out when something is sent.
    fn send(&mut self, app: &AppHandle, now: i64, key: &str, since: i64, value: f64, detail: impl FnOnce() -> Option<String>) {
        let sent = self.sent.get(key).copied().unwrap_or(0);
        if now - sent < SEND_EVERY_MS {
            return;
        }
        if sent < since {
            crate::win32::exit_log(&format!("alert: {key} at {value:.0}"));
        }
        self.sent.insert(key.to_string(), now);
        let _ = app.emit("system:alert", serde_json::json!({ "key": key, "since": since, "value": value, "detail": detail() }));
    }
}

/// `chrome`, `chrome#1`, … grouped; `_Total` and `Idle` dropped; biggest first.
fn group_processes(instances: Vec<(String, f64)>, top: usize) -> Vec<ProcessMemory> {
    let mut groups: Vec<ProcessMemory> = Vec::new();
    for (name, bytes) in instances {
        let base = name.split('#').next().unwrap_or_default();
        if base.is_empty() || base == "_Total" || base == "Idle" {
            continue;
        }
        match groups.iter_mut().find(|g| g.name.eq_ignore_ascii_case(base)) {
            Some(g) => {
                g.bytes += bytes;
                g.processes += 1;
            }
            None => groups.push(ProcessMemory { name: base.to_string(), bytes, processes: 1 }),
        }
    }
    groups.sort_by(|a, b| b.bytes.total_cmp(&a.bytes));
    groups.truncate(top);
    groups
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: i32, buffer: *mut core::ffi::c_void, length: u32, needed: *mut u32) -> i32;
}

/// One process at one moment.
#[derive(Debug, Clone, PartialEq)]
struct ProcessRow {
    pid: u64,
    /// Creation time: a process id is reused, the pair is not.
    started: i64,
    /// Executable name without ".exe", as the performance counters name it.
    name: String,
    /// Processor time so far, all cores, in 100 ns.
    busy: i64,
    /// Private working set in bytes (Task Manager's "Memory").
    private: i64,
}

/// Every process in one call: what Task Manager reads. The Process(*) counters this replaces were built anew for
/// every reading and had to be collected twice, half a second apart.
fn processes() -> Vec<ProcessRow> {
    const SYSTEM_PROCESS_INFORMATION: i32 = 5;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
    let mut size: u32 = 1024 * 1024;
    for _ in 0..5 {
        // u64 storage keeps the records aligned.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let mut needed = 0u32;
        let status = unsafe { NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut needed) };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            // Processes start between two calls: ask for a little more than it named.
            size = needed.max(size) + 128 * 1024;
            continue;
        }
        if status < 0 {
            break;
        }
        return process_rows(unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), buf.len() * 8) });
    }
    Vec::new()
}

/// Pure: the SYSTEM_PROCESS_INFORMATION records (64-bit layout) in `buf`. The name of each is a pointer into the same
/// buffer; the idle process has none and is left out.
fn process_rows(buf: &[u8]) -> Vec<ProcessRow> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(record) = buf.get(at..).filter(|r| r.len() >= 88) {
        let u16_at = |o: usize| u16::from_le_bytes([record[o], record[o + 1]]);
        let i64_at = |o: usize| i64::from_le_bytes(record[o..o + 8].try_into().unwrap_or_default());
        let next = u32::from_le_bytes([record[0], record[1], record[2], record[3]]) as usize;
        let name_at = (i64_at(64) as usize).wrapping_sub(buf.as_ptr() as usize);
        let name = buf.get(name_at..name_at.saturating_add(u16_at(56) as usize)).unwrap_or_default();
        let name = String::from_utf16_lossy(&name.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>());
        if !name.is_empty() {
            let stem = name.len().checked_sub(4).filter(|cut| name.is_char_boundary(*cut) && name[*cut..].eq_ignore_ascii_case(".exe"));
            let name = match stem {
                Some(cut) => name[..cut].to_string(),
                None if name == "MemCompression" => "Memory Compression".to_string(),
                None => name,
            };
            out.push(ProcessRow { pid: i64_at(80) as u64, started: i64_at(32), name, busy: i64_at(40) + i64_at(48), private: i64_at(8) });
        }
        if next == 0 {
            break;
        }
        at += next;
    }
    out
}

/// Pure: percent of one core per process between two readings `secs` apart (a process started in between counts from 0).
fn process_shares(before: &[ProcessRow], now: &[ProcessRow], secs: f64) -> Vec<(String, f64)> {
    let old: std::collections::HashMap<(u64, i64), i64> = before.iter().map(|p| ((p.pid, p.started), p.busy)).collect();
    now.iter()
        .map(|p| {
            let spent = (p.busy - old.get(&(p.pid, p.started)).copied().unwrap_or(0)).max(0);
            (p.name.clone(), spent as f64 / (secs.max(0.001) * 1e7) * 100.0)
        })
        .collect()
}

fn private_bytes(rows: &[ProcessRow]) -> Vec<(String, f64)> {
    rows.iter().map(|p| (p.name.clone(), p.private as f64)).collect()
}

fn top_memory() -> Vec<ProcessMemory> {
    group_processes(private_bytes(&processes()), 6)
}

/// `with_temp`: also ask each drive for its temperature.
fn drives(with_temp: bool) -> Vec<DriveSpace> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| {
            let letter = (b'A' + i) as char;
            let wide = super::wide(&format!("{letter}:\\"));
            if unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) } != DRIVE_FIXED {
                return None;
            }
            let (mut free, mut total) = (0u64, 0u64);
            unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), Some(&mut total), None) }.ok()?;
            (total > 0).then(|| DriveSpace { root: format!("{letter}:"), free_gb: free as f64 / GIB, total_gb: total as f64 / GIB, temp_c: if with_temp { drive_temp(letter) } else { None } })
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessCpu {
    pub name: String,
    /// Share of the whole CPU (all cores), 0..100.
    pub percent: f64,
    pub processes: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopProcesses {
    pub cpu: Vec<ProcessCpu>,
    pub memory: Vec<ProcessMemory>,
}

/// `\Process(*)\% Processor Time` is per core (8 cores at full load = 800): back to 0..100.
fn whole_cpu(per_core_sum: f64, cores: usize) -> f64 {
    (per_core_sum / cores.max(1) as f64).clamp(0.0, 100.0)
}

/// The last reading of `top_processes`: the next one is compared with it.
struct ProcessReading {
    at: Instant,
    rows: Vec<ProcessRow>,
    shares: Vec<(String, f64)>,
}

static PROCESSES: Mutex<Option<ProcessReading>> = Mutex::new(None);
/// A second caller this soon (another dock, the battery panel) gets the same answer.
const PROCESSES_SAME: Duration = Duration::from_secs(1);
/// An earlier reading older than this says nothing about now.
const PROCESSES_STALE: Duration = Duration::from_secs(10);

/// Top CPU / Top RAM tiles: busiest apps since the last poll (over 0.5 s when there was none lately), and the biggest
/// by memory.
pub fn top_processes(top: usize) -> TopProcesses {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut last = PROCESSES.lock();
    if !last.as_ref().is_some_and(|l| l.at.elapsed() < PROCESSES_SAME) {
        let (since, before) = match last.take().filter(|l| l.at.elapsed() < PROCESSES_STALE) {
            Some(l) => (l.at, l.rows),
            None => {
                let first = (Instant::now(), processes());
                std::thread::sleep(Duration::from_millis(500));
                first
            }
        };
        let (at, rows) = (Instant::now(), processes());
        // A reading that failed is not a machine where everything just started.
        let shares = if before.is_empty() { Vec::new() } else { process_shares(&before, &rows, at.duration_since(since).as_secs_f64()) };
        *last = Some(ProcessReading { at, rows, shares });
    }
    let Some(reading) = last.as_ref() else { return TopProcesses { cpu: Vec::new(), memory: Vec::new() } };
    let cpu = group_processes(reading.shares.clone(), top)
        .into_iter()
        .map(|p| ProcessCpu { name: p.name, percent: whole_cpu(p.bytes, cores), processes: p.processes })
        .collect();
    TopProcesses { cpu, memory: group_processes(private_bytes(&reading.rows), top) }
}

/// Flyout snapshot: polled every 2 s while the system monitor flyout is open.
pub fn details() -> SystemDetails {
    static GPU_NAME: Lazy<Option<String>> = Lazy::new(|| gpu_adapter().map(|g| g.0));
    SystemDetails { cores: CORES.lock().clone(), top_memory: top_memory(), drives: drives(true), gpu_name: GPU_NAME.clone(), temps: ZONES.lock().clone(), gpus: gpus() }
}

#[cfg(test)]
mod monitor_tests {
    use super::*;

    fn inst(name: &str, v: f64) -> (String, f64) {
        (name.to_string(), v)
    }

    #[test]
    fn gpu_is_the_busiest_engine_summed_over_processes() {
        let samples = [
            inst("pid_10_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 30.0),
            inst("pid_22_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 25.0),
            inst("pid_10_luid_0x0_0xA_phys_0_eng_3_engtype_VideoDecode", 40.0),
        ];
        assert_eq!(gpu_busy(&samples), 55.0);
        assert_eq!(gpu_busy(&[inst("pid_1_luid_x_eng_0", 80.0), inst("pid_2_luid_x_eng_0", 70.0)]), 100.0);
    }

    #[test]
    fn each_adapter_has_its_own_load() {
        let loads = gpu_loads(&[
            inst("pid_10_luid_0x00000000_0x0000D1C3_phys_0_eng_0_engtype_3D", 30.0),
            inst("pid_22_luid_0x00000000_0x0000D1C3_phys_0_eng_0_engtype_3D", 25.0),
            inst("pid_10_luid_0x00000000_0x0001AB00_phys_0_eng_0_engtype_3D", 4.0),
        ]);
        assert_eq!(loads.get("luid_0x00000000_0x0000d1c3"), Some(&55.0));
        assert_eq!(loads.get("luid_0x00000000_0x0001ab00"), Some(&4.0));
        assert_eq!(loads.len(), 2);
    }

    #[test]
    fn a_gpu_driver_that_reports_nothing_shows_nothing_and_a_stopped_fan_reads_zero() {
        assert_eq!(gpu_reading(523, 1850, 5200), (Some(52.3), Some(1850)));
        assert_eq!(gpu_reading(0, 0, 0), (None, None));
        assert_eq!(gpu_reading(410, 0, 5200), (Some(41.0), Some(0)));
        assert_eq!(gpu_reading(u32::MAX, u32::MAX, 0), (None, None));
    }

    #[test]
    fn cores_are_ordered_numerically_without_total() {
        let cores = per_core(vec![inst("10", 5.0), inst("_Total", 50.0), inst("2", 20.0), inst("0", 1.0)]);
        assert_eq!(cores, vec![1.0, 20.0, 5.0]);
    }

    #[test]
    fn per_core_cpu_is_scaled_to_the_whole_machine() {
        assert_eq!(whole_cpu(400.0, 8), 50.0);
        assert_eq!(whole_cpu(900.0, 8), 100.0);
        assert_eq!(whole_cpu(12.0, 0), 12.0);
    }

    #[test]
    fn processes_group_by_name_biggest_first() {
        let top = group_processes(vec![inst("chrome", 100.0), inst("code", 300.0), inst("chrome#1", 250.0), inst("_Total", 9e9), inst("Idle", 1.0)], 5);
        assert_eq!(top.iter().map(|p| (p.name.as_str(), p.bytes, p.processes)).collect::<Vec<_>>(), vec![("chrome", 350.0, 2), ("code", 300.0, 1)]);
    }

    /// A SYSTEM_PROCESS_INFORMATION record at `at` in `buf`, its name right behind it.
    fn put_process(buf: &mut [u8], at: usize, next: usize, pid: u64, name: &str, times: [i64; 3], private: i64) {
        let base = buf.as_ptr() as usize;
        let mut put = |o: usize, bytes: &[u8]| buf[at + o..at + o + bytes.len()].copy_from_slice(bytes);
        put(0, &(next as u32).to_le_bytes());
        put(8, &private.to_le_bytes());
        for (i, t) in times.iter().enumerate() {
            put(32 + i * 8, &t.to_le_bytes());
        }
        let wide: Vec<u8> = name.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        put(56, &(wide.len() as u16).to_le_bytes());
        put(64, &if name.is_empty() { 0 } else { base + at + 88 }.to_le_bytes());
        put(80, &pid.to_le_bytes());
        put(88, &wide);
    }

    #[test]
    fn process_records_give_name_times_and_private_memory() {
        let mut buf = vec![0u8; 600];
        put_process(&mut buf, 0, 200, 0, "", [0, 0, 900], 8);
        put_process(&mut buf, 200, 200, 10, "Chrome.EXE", [5, 30, 12], 4096);
        put_process(&mut buf, 400, 0, 11, "MemCompression", [6, 0, 7], 50);
        let row = |pid, started, name: &str, busy, private| ProcessRow { pid, started, name: name.into(), busy, private };
        assert_eq!(process_rows(&buf), vec![row(10, 5, "Chrome", 42, 4096), row(11, 6, "Memory Compression", 7, 50)]);
        assert!(process_rows(&buf[..40]).is_empty());
    }

    #[test]
    fn processor_share_is_the_time_spent_between_two_readings() {
        let row = |pid, started, busy| ProcessRow { pid, started, name: format!("p{pid}"), busy, private: 0 };
        // 2 s apart: 1 s of one core, a reused process id, and one that did nothing.
        let shares = process_shares(&[row(1, 5, 1_000), row(2, 5, 90_000_000), row(3, 5, 7)], &[row(1, 5, 10_001_000), row(2, 9, 5_000_000), row(3, 5, 7)], 2.0);
        assert_eq!(shares, vec![("p1".to_string(), 50.0), ("p2".to_string(), 25.0), ("p3".to_string(), 0.0)]);
    }

    /// The real machine: this test process is in the list, under its own name, with memory.
    #[test]
    fn real_processes_are_read() {
        let rows = processes();
        let own = rows.iter().find(|p| p.pid == u64::from(std::process::id())).expect("own process listed");
        let exe = std::env::current_exe().unwrap();
        assert!(own.name.eq_ignore_ascii_case(&exe.file_stem().unwrap().to_string_lossy()), "{own:?}");
        assert!(own.private > 100_000 && own.started > 0, "{own:?}");
    }

    #[test]
    fn the_first_window_after_history_only_wakes_the_sampler() {
        let labels = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(demand_wakes(&[], "history", true));
        assert!(!demand_wakes(&labels(&["history"]), "history", true));
        assert!(demand_wakes(&labels(&["history"]), "dock", true));
        assert!(!demand_wakes(&labels(&["history"]), "dock", false));
        assert!(!demand_wakes(&labels(&["history", "dock"]), "flyout", true));
    }

    #[test]
    fn every_zone_is_listed_hottest_first_under_its_firmware_name() {
        let zones = zone_temps(&[inst("\\_TZ.THM0", 3181.5), inst("\\_TZ.TZ01", 0.0)], &[inst("\\_TZ.THM0", 318.0), inst("\\_TZ.TZ01", 324.0), inst("\\_TZ.BAD", 5000.0)]);
        assert_eq!(zones.iter().map(|z| z.name.as_str()).collect::<Vec<_>>(), vec!["TZ01", "THM0"]);
        assert!((zones[0].celsius - 50.85).abs() < 1e-9 && (zones[1].celsius - 45.0).abs() < 1e-9);
    }

    #[test]
    fn only_a_heat_limit_marks_the_processor_as_slowed() {
        // Unconstrained, and limited for electrical current only (bit 2): no mark.
        assert_eq!(heat_limit(&[inst("A", 100.0)], &[inst("A", 0.0)]), None);
        assert_eq!(heat_limit(&[inst("A", 60.0)], &[inst("A", 2.0)]), None);
        // Heat (bit 1), alone or with current: the tightest zone.
        assert_eq!(heat_limit(&[inst("A", 80.0), inst("B", 55.0), inst("C", 20.0)], &[inst("A", 1.0), inst("B", 3.0), inst("C", 2.0)]), Some(55.0));
        // A reason left over on a zone that limits nothing, and a reason without a limit.
        assert_eq!(heat_limit(&[inst("A", 100.0)], &[inst("A", 1.0)]), None);
        assert_eq!(heat_limit(&[], &[inst("A", 1.0)]), Some(0.0));
        // Without the reasons counter: 0 is an unfilled counter, not a limit.
        assert_eq!(heat_limit(&[inst("A", 0.0), inst("B", 100.0)], &[]), None);
        assert_eq!(heat_limit(&[inst("A", 70.0)], &[]), Some(70.0));
    }

    #[test]
    fn the_heat_mark_waits_for_three_samples_both_ways() {
        let mut streak = 0;
        let mut shown = None;
        let steps = [Some(70.0), None, Some(70.0), Some(70.0), Some(60.0), None, None, Some(65.0), None, None, None];
        let seen: Vec<Option<f64>> = steps.iter().map(|now| { shown = heat_shown(shown, *now, &mut streak); shown }).collect();
        assert_eq!(seen, vec![None, None, None, None, Some(60.0), Some(60.0), Some(60.0), Some(65.0), Some(65.0), Some(65.0), None]);
    }

    #[test]
    fn a_drive_without_a_sensor_or_with_a_nonsense_value_has_no_temperature() {
        assert_eq!(drive_reading(1, 41), Some(41.0));
        assert_eq!(drive_reading(0, 41), None);
        assert_eq!(drive_reading(1, 0), None);
        assert_eq!(drive_reading(1, -1), None);
    }

    #[test]
    fn hottest_zone_takes_tenths_per_zone_then_whole_kelvins() {
        // Zone A: tenths win (45.0 °C, not the coarse 44.85). Zone B has no tenths reading: 324 K = 50.85 °C.
        let t = hottest_zone(&[inst("A", 3181.5), inst("B", 0.0)], &[inst("A", 318.0), inst("B", 324.0)]).unwrap();
        assert!((t - 50.85).abs() < 1e-9);
        assert!((hottest_zone(&[inst("A", 3181.5)], &[]).unwrap() - 45.0).abs() < 1e-9);
        // 0 K and absurd readings are no reading.
        assert_eq!(hottest_zone(&[inst("A", 0.0)], &[inst("A", 0.0), inst("B", 5000.0)]), None);
    }

    #[test]
    fn an_integrated_gpu_counts_shared_memory_per_adapter() {
        let mb = |n: f64| n * 1024.0 * 1024.0;
        let dedicated = vec![("luid_a_phys_0".to_string(), mb(90.0)), ("luid_b_phys_0".to_string(), mb(5.0))];
        let shared = vec![("luid_a_phys_0".to_string(), mb(1910.0)), ("luid_b_phys_0".to_string(), mb(40.0))];
        assert_eq!(adapter_memory(dedicated.clone(), shared), Some(mb(2000.0)));
        assert_eq!(adapter_memory(dedicated, Vec::new()), Some(mb(90.0)));
        assert_eq!(adapter_memory(Vec::new(), Vec::new()), None);
    }

    #[test]
    fn gpu_counters_run_only_when_shown_or_for_the_history() {
        assert!(gpu_due(true, false, 7), "a GPU tile is on screen");
        assert!(gpu_due(false, true, 7), "history-only samples are 10 s apart already");
        assert!(gpu_due(false, false, 20), "every 10th live sample feeds the history");
        assert!(!gpu_due(false, false, 7), "a CPU tile alone does not pay for the GPU query");
    }

    #[test]
    fn cjk_languages_show_windows_marks_and_follow_the_ime_mode() {
        assert_eq!(layout_label(0x0804, Some(true)).as_deref(), Some("中")); // zh-CN, Pinyin in Chinese mode
        assert_eq!(layout_label(0x0804, Some(false)).as_deref(), Some("英")); // Pinyin in English mode
        assert_eq!(layout_label(0x0404, None).as_deref(), Some("中")); // zh-TW, mode unknown
        assert_eq!(layout_label(0x0411, Some(true)).as_deref(), Some("あ"));
        assert_eq!(layout_label(0x0412, Some(false)).as_deref(), Some("A"));
        assert_eq!(layout_label(0x0409, Some(true)), None, "English keeps its ISO code");
    }

    #[test]
    fn an_unlisted_keyboard_is_refused() {
        // Checked against the installed list before anything is posted.
        assert_eq!(set_keyboard_layout(0x7777_7777), Err("this keyboard is not installed".to_string()));
    }

    /// Hand check of the keyboard list: `cargo test --lib live_keyboard_layouts -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_keyboard_layouts() {
        let list = keyboard_layouts();
        println!("{list:#?}");
        assert!(!list.is_empty());
        assert!(list.iter().filter(|l| l.active).count() <= 1);
    }

    /// Hand check of the real counters: `cargo test --lib live_pdh_sample -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_pdh_sample() {
        let pdh = Pdh::open().expect("PDH query");
        std::thread::sleep(Duration::from_secs(1));
        let (gpu, vram, cores, temp) = pdh.sample(true, gpu_adapter().is_some_and(|g| g.2));
        println!("gpu {gpu:?} vram {vram:?} cores {} temp {temp:?}", cores.len());
        println!("counters: gpu {} vram {} cores {} zone_tenths {} zone_kelvin {}", pdh.gpu.is_some(), pdh.vram.is_some(), pdh.cores.is_some(), pdh.zone_tenths.is_some(), pdh.zone_kelvin.is_some());
        assert!(!cores.is_empty());
    }
}

#[cfg(test)]
mod network_tests {
    use super::*;

    #[test]
    fn ipv4_comes_out_in_dotted_order() {
        use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6, IN_ADDR, IN_ADDR_0, SOCKADDR, SOCKADDR_IN};
        let v4 = SOCKADDR_IN { sin_family: AF_INET, sin_addr: IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes([192, 168, 1, 20]) } }, ..Default::default() };
        assert_eq!(ipv4_of(&v4 as *const SOCKADDR_IN as *const SOCKADDR), Some(std::net::Ipv4Addr::new(192, 168, 1, 20)));
        let v6 = SOCKADDR_IN { sin_family: AF_INET6, ..Default::default() };
        assert_eq!(ipv4_of(&v6 as *const SOCKADDR_IN as *const SOCKADDR), None);
        assert_eq!(ipv4_of(std::ptr::null()), None);
    }

    fn adapter(index: u32, if_type: u32, up: bool, has_gateway: bool, name: &str) -> Adapter {
        Adapter { index, if_type, up, has_gateway, name: name.into(), description: String::new(), ipv4: None, gateway: None, link_bps: 0 }
    }

    #[test]
    fn default_route_interface_decides_the_type() {
        let list = [adapter(4, IF_TYPE_ETHERNET_CSMACD, true, true, "Ethernet"), adapter(9, IF_TYPE_IEEE80211, true, true, "Wi-Fi")];
        assert_eq!(classify(Some(4), &list), ("ethernet", Some("Ethernet".into())));
        assert_eq!(classify(Some(9), &list), ("wifi", Some("Wi-Fi".into())));
    }

    #[test]
    fn vpn_falls_back_to_the_physical_adapter_wired_first() {
        // 53 = IF_TYPE_PROP_VIRTUAL (VPN tunnel carrying the default route).
        let list = [adapter(20, 53, true, true, "VPN"), adapter(9, IF_TYPE_IEEE80211, true, true, "Wi-Fi"), adapter(4, IF_TYPE_ETHERNET_CSMACD, true, true, "Ethernet")];
        assert_eq!(classify(Some(20), &list), ("ethernet", Some("Ethernet".into())));
        let wifi_only = [adapter(20, 53, true, true, "VPN"), adapter(9, IF_TYPE_IEEE80211, true, true, "Wi-Fi")];
        assert_eq!(classify(Some(20), &wifi_only).0, "wifi");
    }

    #[test]
    fn a_missing_sign_in_shows_at_once_and_no_internet_only_when_it_lasts() {
        let mut streak = 0;
        assert_eq!(blocked_shown(Some("signIn"), &mut streak), Some("signIn"));
        assert_eq!(blocked_shown(None, &mut streak), None);
        // Just connected: two readings without internet, then online.
        assert_eq!([Some("noInternet"), Some("noInternet"), None].map(|n| blocked_shown(n, &mut streak)), [None, None, None]);
        assert_eq!([Some("noInternet"); 4].map(|n| blocked_shown(n, &mut streak)), [None, None, Some("noInternet"), Some("noInternet")]);
        assert_eq!(blocked_shown(Some("signIn"), &mut streak), Some("signIn"));
    }

    #[test]
    fn no_route_and_no_gateway_is_disconnected() {
        let list = [adapter(4, IF_TYPE_ETHERNET_CSMACD, false, false, "Ethernet"), adapter(9, IF_TYPE_IEEE80211, true, false, "Wi-Fi")];
        assert_eq!(classify(None, &list), ("disconnected", None));
        assert_eq!(classify(None, &[]), ("disconnected", None));
    }

    /// The real machine: always one of the three states, with a name when connected.
    #[test]
    fn real_connection_is_classified() {
        let (kind, name) = network_connection();
        println!("network: {kind} {name:?}");
        assert!(matches!(kind, "ethernet" | "wifi" | "disconnected"));
        assert_eq!(kind == "disconnected", name.is_none());
    }
}

#[cfg(test)]
mod charging_tests {
    use super::charging_shown;

    #[test]
    fn plug_and_bolt_swap_only_after_the_reading_holds_but_the_cable_shows_at_once() {
        let mut streak = 0;
        // Plugged in: shown at once, charging.
        let mut shown = charging_shown((false, false), (true, true), &mut streak);
        assert_eq!(shown, (true, true));
        // A charge limit starts holding: one stray sample changes nothing, three in a row do.
        shown = charging_shown(shown, (true, false), &mut streak);
        assert_eq!(shown, (true, true));
        shown = charging_shown(shown, (true, true), &mut streak);
        assert_eq!((shown, streak), ((true, true), 0));
        for expect in [(true, true), (true, true), (true, false)] {
            shown = charging_shown(shown, (true, false), &mut streak);
            assert_eq!(shown, expect);
        }
        // Unplugged: at once, and a charging bit without mains never counts as charging.
        shown = charging_shown(shown, (false, true), &mut streak);
        assert_eq!(shown, (false, false));
    }
}
