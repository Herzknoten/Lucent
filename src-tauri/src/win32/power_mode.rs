//! Windows' « Power mode » (Settings › System › Power & battery) for the Battery panel (Richard, 2026-12-10: « look
//! into what's going on with the laptop mode, Dell Optimizer and the battery settings, and embed it into Herzbar »).
//! His laptop sat on « Best power efficiency » plugged in AND on battery, which throttles it at the desk.
//!
//! The mode is a power-scheme overlay: Windows keeps one for mains and one for battery
//! (`ActiveOverlayAcPowerScheme` / `ActiveOverlayDcPowerScheme` under the power schemes key, readable without
//! elevation) and applies the current source's one. `PowerSetActiveOverlayScheme` (powrprof, what Settings calls)
//! sets the mode for the source the PC is on now, so the panel switches that one and shows the other.
//! Dell's own modes (thermal profile, charge limit) need Dell Command | Monitor's WMI, which is not installed: the
//! panel opens Dell Optimizer instead.

use serde::Serialize;
use windows::core::GUID;

pub const BEST_EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
pub const BALANCED: GUID = GUID::zeroed();
pub const BEST_PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PowerMode {
    /// "efficiency" | "balanced" | "performance" | "unknown", for mains and battery.
    pub ac: String,
    pub dc: String,
    pub on_ac: bool,
    /// Dell Optimizer's Start-menu shortcut, when installed (the panel's « Dell Optimizer » opens it).
    pub dell_optimizer: Option<String>,
}

/// Pure: an overlay GUID (as stored) to the panel's name.
pub fn name_of(guid: &str) -> &'static str {
    match guid.trim().trim_matches(['{', '}']).to_ascii_lowercase().as_str() {
        "961cc777-2547-4f9d-8174-7d86181b8a7a" | "3af9b8d9-7c97-431d-ad78-34a8bfea439f" => "efficiency",
        "" | "00000000-0000-0000-0000-000000000000" | "381b4222-f694-41f0-9685-ff5bb260df2e" => "balanced",
        "ded574b5-45a0-4f42-8737-46345c09c238" => "performance",
        _ => "unknown",
    }
}

pub fn guid_of(name: &str) -> Option<GUID> {
    match name {
        "efficiency" => Some(BEST_EFFICIENCY),
        "balanced" => Some(BALANCED),
        "performance" => Some(BEST_PERFORMANCE),
        _ => None,
    }
}

fn overlay(value: windows::core::PCWSTR) -> String {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let mut buf = [0u16; 64];
    let mut size = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows::core::w!("SYSTEM\\CurrentControlSet\\Control\\Power\\User\\PowerSchemes"),
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    // No value = never changed = Balanced.
    if ok.is_err() { String::new() } else { super::from_wide(&buf) }
}

/// The current source's overlay as Windows applies it (covers a fresh switch before the registry is read back).
fn effective() -> Option<String> {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    type Get = unsafe extern "system" fn(*mut GUID) -> u32;
    unsafe {
        let lib = LoadLibraryW(windows::core::w!("powrprof.dll")).ok()?;
        let proc = GetProcAddress(lib, windows::core::s!("PowerGetEffectiveOverlayScheme"))?;
        let get: Get = std::mem::transmute(proc);
        let mut guid = GUID::zeroed();
        (get(&mut guid) == 0).then(|| format!("{guid:?}"))
    }
}

fn on_ac() -> bool {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).is_ok() && s.ACLineStatus == 1 }
}

/// Dell Optimizer's Start-menu shortcut (all users first, then this user's), searched two levels deep.
fn dell_optimizer() -> Option<String> {
    let roots = [
        std::env::var_os("ProgramData").map(|p| std::path::PathBuf::from(p).join("Microsoft\\Windows\\Start Menu\\Programs")),
        std::env::var_os("APPDATA").map(|p| std::path::PathBuf::from(p).join("Microsoft\\Windows\\Start Menu\\Programs")),
    ];
    fn find(dir: &std::path::Path, depth: u8) -> Option<std::path::PathBuf> {
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if path.is_dir() {
                if depth > 0 {
                    if let Some(hit) = find(&path, depth - 1) {
                        return Some(hit);
                    }
                }
            } else if name.starts_with("dell optimizer") && name.ends_with(".lnk") {
                return Some(path);
            }
        }
        None
    }
    roots.into_iter().flatten().find_map(|r| find(&r, 2)).map(|p| p.to_string_lossy().into_owned())
}

pub fn read() -> PowerMode {
    let ac_power = on_ac();
    let mut ac = name_of(&overlay(windows::core::w!("ActiveOverlayAcPowerScheme"))).to_string();
    let mut dc = name_of(&overlay(windows::core::w!("ActiveOverlayDcPowerScheme"))).to_string();
    if let Some(now) = effective() {
        let now = name_of(&now).to_string();
        if now != "unknown" {
            if ac_power { ac = now } else { dc = now }
        }
    }
    PowerMode { ac, dc, on_ac: ac_power, dell_optimizer: dell_optimizer() }
}

/// Set the mode for the source the PC is on now, as Settings does.
pub fn set(name: &str) -> Result<PowerMode, String> {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    type Set = unsafe extern "system" fn(GUID) -> u32;
    let guid = guid_of(name).ok_or_else(|| format!("unknown power mode {name}"))?;
    unsafe {
        let lib = LoadLibraryW(windows::core::w!("powrprof.dll")).map_err(|e| e.to_string())?;
        let proc = GetProcAddress(lib, windows::core::s!("PowerSetActiveOverlayScheme")).ok_or("PowerSetActiveOverlayScheme is missing")?;
        let set: Set = std::mem::transmute(proc);
        let err = set(guid);
        if err != 0 {
            return Err(format!("Windows refused the power mode (error {err})"));
        }
    }
    Ok(read())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_names() {
        assert_eq!(name_of("961cc777-2547-4f9d-8174-7d86181b8a7a"), "efficiency");
        assert_eq!(name_of("{DED574B5-45A0-4F42-8737-46345C09C238}"), "performance");
        assert_eq!(name_of(""), "balanced");
        assert_eq!(name_of("00000000-0000-0000-0000-000000000000"), "balanced");
        assert_eq!(name_of("12345678-0000-0000-0000-000000000000"), "unknown");
    }
}
