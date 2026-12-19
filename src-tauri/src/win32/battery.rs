//! Battery details for the Battery tile's panel: what `GetSystemPowerStatus` knows (charge, mains,
//! Windows' own time-left estimate) plus what only the battery driver reports, read the documented way
//! (`GUID_DEVICE_BATTERY` interface -> `IOCTL_BATTERY_QUERY_TAG` -> `IOCTL_BATTERY_QUERY_INFORMATION` /
//! `IOCTL_BATTERY_QUERY_STATUS`): design and full-charge capacity, cycle count, charge rate, voltage.
//! Read on demand when the panel opens, never on a timer. No elevation is needed.

use serde::Serialize;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Power::{
    BATTERY_INFORMATION, BATTERY_QUERY_INFORMATION, BATTERY_STATUS, BATTERY_UNKNOWN_RATE, BATTERY_WAIT_STATUS, BatteryInformation,
    GUID_DEVICE_BATTERY, GetSystemPowerStatus, IOCTL_BATTERY_QUERY_INFORMATION, IOCTL_BATTERY_QUERY_STATUS, IOCTL_BATTERY_QUERY_TAG,
    SYSTEM_POWER_STATUS,
};
use windows::core::PCWSTR;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryDetails {
    pub present: bool,
    pub percent: Option<u8>,
    pub on_ac: bool,
    pub charging: bool,
    /// Seconds until empty (on battery) or full (charging); `None` while Windows is still estimating.
    pub seconds_left: Option<u32>,
    /// Watts flowing in (positive) or out (negative), when the driver reports a rate.
    pub rate_watts: Option<f64>,
    pub voltage: Option<f64>,
    pub design_mwh: Option<u32>,
    pub full_mwh: Option<u32>,
    pub remaining_mwh: Option<u32>,
    /// Full-charge capacity as a share of the design capacity.
    pub health_percent: Option<f64>,
    pub cycle_count: Option<u32>,
    pub chemistry: Option<String>,
}

/// What the driver answered, before the arithmetic.
#[derive(Debug, Clone, Copy, Default)]
pub struct DriverReading {
    pub design_mwh: u32,
    pub full_mwh: u32,
    pub cycle_count: u32,
    pub chemistry: [u8; 4],
    pub remaining_mwh: u32,
    /// mW, `BATTERY_UNKNOWN_RATE` (as i32) when unknown.
    pub rate_mw: i32,
    pub voltage_mv: u32,
}

/// Pure: combine `GetSystemPowerStatus` fields with an optional driver reading.
/// `life_seconds` is SYSTEM_POWER_STATUS.BatteryLifeTime (u32::MAX = unknown).
pub fn combine(present: bool, percent: Option<u8>, on_ac: bool, charging_flag: bool, life_seconds: u32, driver: Option<DriverReading>) -> BatteryDetails {
    let mut out = BatteryDetails { present, percent, on_ac, charging: charging_flag, ..Default::default() };
    if !present {
        return out;
    }
    let windows_estimate = (life_seconds != u32::MAX && !on_ac).then_some(life_seconds);
    out.seconds_left = windows_estimate;
    let Some(d) = driver else { return out };
    let known = |v: u32| (v != 0 && v != u32::MAX).then_some(v);
    out.design_mwh = known(d.design_mwh);
    out.full_mwh = known(d.full_mwh);
    out.remaining_mwh = (d.remaining_mwh != u32::MAX).then_some(d.remaining_mwh);
    out.cycle_count = (d.cycle_count != 0).then_some(d.cycle_count);
    out.voltage = known(d.voltage_mv).map(|mv| mv as f64 / 1000.0);
    let rate = (d.rate_mw != BATTERY_UNKNOWN_RATE as i32 && d.rate_mw != 0).then_some(d.rate_mw);
    out.rate_watts = rate.map(|mw| mw as f64 / 1000.0);
    if rate.is_some_and(|r| r > 0) {
        out.charging = true;
    }
    if let (Some(full), Some(design)) = (out.full_mwh, out.design_mwh) {
        out.health_percent = Some((full as f64 / design as f64 * 1000.0).round() / 10.0);
    }
    // Time to full while charging: what is left to fill at the current rate (Windows gives none).
    if let (Some(r), Some(full), Some(now)) = (rate, out.full_mwh, out.remaining_mwh) {
        if r > 0 && full > now {
            out.seconds_left = Some(((full - now) as f64 / r as f64 * 3600.0) as u32);
        } else if r < 0 && out.seconds_left.is_none() {
            out.seconds_left = Some((now as f64 / (-r) as f64 * 3600.0) as u32);
        }
    }
    let chem: String = d.chemistry.iter().take_while(|b| **b != 0).map(|b| *b as char).collect::<String>().trim().to_string();
    out.chemistry = (!chem.is_empty() && chem.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then_some(chem);
    out
}

struct DevInfo(HDEVINFO);
impl Drop for DevInfo {
    fn drop(&mut self) {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn ioctl<I, O: Default>(h: HANDLE, code: u32, input: &I) -> Option<O> {
    let mut out = O::default();
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            h,
            code,
            Some(input as *const I as *const _),
            size_of::<I>() as u32,
            Some(&mut out as *mut O as *mut _),
            size_of::<O>() as u32,
            Some(&mut returned),
            None,
        )
        .ok()?;
    }
    (returned as usize >= size_of::<O>()).then_some(out)
}

/// The first system battery's driver reading.
fn driver_reading() -> Option<DriverReading> {
    unsafe {
        let set = DevInfo(SetupDiGetClassDevsW(Some(&GUID_DEVICE_BATTERY), PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE).ok()?);
        for index in 0..8u32 {
            let mut iface = SP_DEVICE_INTERFACE_DATA { cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
            if SetupDiEnumDeviceInterfaces(set.0, None, &GUID_DEVICE_BATTERY, index, &mut iface).is_err() {
                break;
            }
            let mut required = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(set.0, &iface, None, 0, Some(&mut required), None);
            if required == 0 {
                continue;
            }
            let mut storage = vec![0u32; (required as usize).div_ceil(4)];
            let detail = storage.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(set.0, &iface, Some(detail), required, None, None).is_err() {
                continue;
            }
            let path = PCWSTR(std::ptr::addr_of!((*detail).DevicePath) as *const u16);
            let Ok(h) = CreateFileW(path, (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) else {
                continue;
            };
            let h = Handle(h);
            let wait: u32 = 0;
            let Some(tag) = ioctl::<u32, u32>(h.0, IOCTL_BATTERY_QUERY_TAG, &wait).filter(|t| *t != 0) else { continue };
            let query = BATTERY_QUERY_INFORMATION { BatteryTag: tag, InformationLevel: BatteryInformation, AtRate: 0 };
            let Some(info) = ioctl::<_, BATTERY_INFORMATION>(h.0, IOCTL_BATTERY_QUERY_INFORMATION, &query) else { continue };
            let status_query = BATTERY_WAIT_STATUS { BatteryTag: tag, ..Default::default() };
            let status = ioctl::<_, BATTERY_STATUS>(h.0, IOCTL_BATTERY_QUERY_STATUS, &status_query).unwrap_or_default();
            return Some(DriverReading {
                design_mwh: info.DesignedCapacity,
                full_mwh: info.FullChargedCapacity,
                cycle_count: info.CycleCount,
                chemistry: info.Chemistry,
                remaining_mwh: if status.Capacity == 0 && status.Voltage == 0 { u32::MAX } else { status.Capacity },
                rate_mw: status.Rate,
                voltage_mv: status.Voltage,
            });
        }
        None
    }
}

pub fn details() -> BatteryDetails {
    let mut s = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut s) }.is_err() {
        return BatteryDetails::default();
    }
    // BatteryFlag 128 = no system battery, 255 = unknown; 8 = charging.
    let present = s.BatteryFlag != 128 && s.BatteryFlag != 255;
    let percent = (present && s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent);
    combine(present, percent, s.ACLineStatus == 1, present && s.BatteryFlag & 8 != 0, s.BatteryLifeTime, if present { driver_reading() } else { None })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(full: u32, now: u32, rate: i32) -> DriverReading {
        DriverReading { design_mwh: 60_000, full_mwh: full, cycle_count: 212, chemistry: *b"LION", remaining_mwh: now, rate_mw: rate, voltage_mv: 12_400 }
    }

    #[test]
    fn charging_time_comes_from_the_rate() {
        // 30 Wh to fill at 30 W: one hour.
        let d = combine(true, Some(50), true, true, u32::MAX, Some(reading(54_000, 24_000, 30_000)));
        assert_eq!(d.seconds_left, Some(3600));
        assert_eq!(d.rate_watts, Some(30.0));
        assert_eq!(d.health_percent, Some(90.0));
        assert_eq!(d.cycle_count, Some(212));
        assert_eq!(d.chemistry.as_deref(), Some("LION"));
        assert_eq!(d.voltage, Some(12.4));
    }

    #[test]
    fn on_battery_windows_estimate_wins_and_rate_is_the_fallback() {
        let d = combine(true, Some(50), false, false, 5_400, Some(reading(54_000, 27_000, -9_000)));
        assert_eq!(d.seconds_left, Some(5_400));
        assert!(!d.charging);
        // Windows still estimating: 27 Wh at 9 W is three hours.
        let d = combine(true, Some(50), false, false, u32::MAX, Some(reading(54_000, 27_000, -9_000)));
        assert_eq!(d.seconds_left, Some(3 * 3600));
    }

    #[test]
    fn unknown_driver_values_stay_unknown() {
        let unknown = DriverReading { rate_mw: BATTERY_UNKNOWN_RATE as i32, remaining_mwh: u32::MAX, ..Default::default() };
        let d = combine(true, Some(80), true, false, u32::MAX, Some(unknown));
        assert_eq!((d.design_mwh, d.health_percent, d.rate_watts, d.seconds_left, d.cycle_count), (None, None, None, None, None));
        let none = combine(false, None, true, false, u32::MAX, None);
        assert!(!none.present && none.percent.is_none());
    }
}
