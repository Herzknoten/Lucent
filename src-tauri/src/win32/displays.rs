//! « Audio & Video » page, Video tab, Displays (Richard, 2026-12-12): per monitor resolution, refresh rate,
//! rotation, HDR and brightness; the projection mode (Win+P) and the main monitor. Every layout change (mode,
//! rotation, projection, main monitor) undoes itself after `REVERT_AFTER` unless the page confirms it, like
//! Windows' own « Keep these display settings? », so a mode the screen cannot show never strands it.

use std::time::Duration;

use parking_lot::Mutex;
use serde::Serialize;
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DISPLAYCONFIG_TOPOLOGY_CLONE, DISPLAYCONFIG_TOPOLOGY_EXTEND, DISPLAYCONFIG_TOPOLOGY_EXTERNAL, DISPLAYCONFIG_TOPOLOGY_ID,
    DISPLAYCONFIG_TOPOLOGY_INTERNAL, DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes, QDC_DATABASE_CURRENT,
    QDC_ONLY_ACTIVE_PATHS, QUERY_DISPLAY_CONFIG_FLAGS, QueryDisplayConfig, SDC_APPLY, SDC_TOPOLOGY_CLONE, SDC_TOPOLOGY_EXTEND, SDC_TOPOLOGY_EXTERNAL,
    SDC_TOPOLOGY_INTERNAL, SDC_ALLOW_CHANGES, SDC_SAVE_TO_DATABASE, SDC_USE_SUPPLIED_DISPLAY_CONFIG, SET_DISPLAY_CONFIG_FLAGS, SetDisplayConfig,
};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Gdi::{
    CDS_NORESET, CDS_SET_PRIMARY, CDS_TYPE, CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODE_DISPLAY_ORIENTATION, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
    DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICEW, DM_DISPLAYFREQUENCY, DM_DISPLAYORIENTATION, DM_PELSHEIGHT, DM_PELSWIDTH, DM_POSITION,
    ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_FLAGS, ENUM_DISPLAY_SETTINGS_MODE, EnumDisplayDevicesW, EnumDisplaySettingsExW,
};
use windows::core::PCWSTR;

use super::{from_wide, wide};

pub const REVERT_AFTER: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    /// GDI name, `\\.\DISPLAY1`: what every command takes.
    pub device: String,
    pub name: String,
    pub internal: bool,
    pub primary: bool,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
    /// 0 landscape, 1 portrait, 2 landscape flipped, 3 portrait flipped.
    pub orientation: u32,
    /// Every resolution the monitor offers, largest first (in its current orientation).
    pub resolutions: Vec<[u32; 2]>,
    /// Refresh rates offered at the current resolution, highest first.
    pub refreshes: Vec<u32>,
    pub hdr_supported: bool,
    pub hdr_on: bool,
    /// The id `set_brightness` takes, when the monitor's brightness can be changed.
    pub brightness_id: Option<String>,
    pub brightness: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplaysState {
    pub monitors: Vec<Monitor>,
    /// "extend" | "clone" | "internal" | "external" | "".
    pub topology: &'static str,
    /// Seconds left before the last change undoes itself; 0 = nothing pending.
    pub pending: u32,
}

// ------------------------------------------------------------------------------------------- pure helpers

/// Largest first, no duplicates; portrait orientations swap the driver's landscape modes.
pub fn tidy_resolutions(modes: &[(u32, u32)], portrait: bool) -> Vec<[u32; 2]> {
    let mut out: Vec<[u32; 2]> = modes.iter().map(|&(w, h)| if portrait { [h, w] } else { [w, h] }).collect();
    out.sort_by(|a, b| (b[0] * b[1]).cmp(&(a[0] * a[1])).then(b[0].cmp(&a[0])));
    out.dedup();
    out
}

/// Positions after making the monitor at `(px, py)` the main one (it moves to 0,0, the rest keep their layout).
pub fn shift_for_primary(positions: &[(i32, i32)], px: i32, py: i32) -> Vec<(i32, i32)> {
    positions.iter().map(|&(x, y)| (x - px, y - py)).collect()
}

pub fn topology_name(id: i32) -> &'static str {
    match id {
        x if x == DISPLAYCONFIG_TOPOLOGY_EXTEND.0 => "extend",
        x if x == DISPLAYCONFIG_TOPOLOGY_CLONE.0 => "clone",
        x if x == DISPLAYCONFIG_TOPOLOGY_INTERNAL.0 => "internal",
        x if x == DISPLAYCONFIG_TOPOLOGY_EXTERNAL.0 => "external",
        _ => "",
    }
}

// ------------------------------------------------------------------------------------------- reading

struct Target {
    adapter: LUID,
    id: u32,
    name: String,
    internal: bool,
    hdr_supported: bool,
    hdr_on: bool,
}

fn header(kind: windows::Win32::Devices::Display::DISPLAYCONFIG_DEVICE_INFO_TYPE, size: usize, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: kind, size: size as u32, adapterId: adapter, id }
}

fn paths(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> (Vec<DISPLAYCONFIG_PATH_INFO>, Option<i32>) {
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(flags, &mut np, &mut nm).is_err() {
            return (Vec::new(), None);
        }
        let mut p = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut m = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        let mut topo = DISPLAYCONFIG_TOPOLOGY_ID::default();
        let want_topo = flags == QDC_DATABASE_CURRENT;
        let err = QueryDisplayConfig(flags, &mut np, p.as_mut_ptr(), &mut nm, m.as_mut_ptr(), want_topo.then_some(&mut topo as *mut _));
        if err.is_err() {
            return (Vec::new(), None);
        }
        p.truncate(np as usize);
        (p, want_topo.then_some(topo.0))
    }
}

/// GDI device name -> its monitor (friendly name, internal panel, HDR) through the active display paths.
fn targets() -> Vec<(String, Target)> {
    let mut out = Vec::new();
    for path in paths(QDC_ONLY_ACTIVE_PATHS).0 {
        unsafe {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: header(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(), path.sourceInfo.adapterId, path.sourceInfo.id),
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 {
                continue;
            }
            let (adapter, id) = (path.targetInfo.adapterId, path.targetInfo.id);
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: header(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(), adapter, id),
                ..Default::default()
            };
            let name = if DisplayConfigGetDeviceInfo(&mut target.header) == 0 { from_wide(&target.monitorFriendlyDeviceName) } else { String::new() };
            let tech = path.targetInfo.outputTechnology;
            let internal = tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED;
            let mut color = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
                header: header(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(), adapter, id),
                ..Default::default()
            };
            let bits = if DisplayConfigGetDeviceInfo(&mut color.header) == 0 { color.Anonymous.value } else { 0 };
            out.push((
                from_wide(&source.viewGdiDeviceName),
                Target { adapter, id, name, internal, hdr_supported: bits & 1 != 0, hdr_on: bits & 2 != 0 },
            ));
        }
    }
    out
}

fn devmode() -> DEVMODEW {
    DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() }
}

fn current_mode(device: &str) -> Option<DEVMODEW> {
    let w = wide(device);
    let mut dm = devmode();
    unsafe { EnumDisplaySettingsExW(PCWSTR(w.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm, ENUM_DISPLAY_SETTINGS_FLAGS(0)).as_bool().then_some(dm) }
}

/// Every mode the driver offers for `device`: (width, height, refresh) in landscape terms.
fn modes(device: &str) -> Vec<(u32, u32, u32)> {
    let w = wide(device);
    let mut out = Vec::new();
    let mut i = 0u32;
    loop {
        let mut dm = devmode();
        if !unsafe { EnumDisplaySettingsExW(PCWSTR(w.as_ptr()), ENUM_DISPLAY_SETTINGS_MODE(i), &mut dm, ENUM_DISPLAY_SETTINGS_FLAGS(0)) }.as_bool() {
            break;
        }
        if dm.dmBitsPerPel >= 24 {
            out.push((dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency));
        }
        i += 1;
        if i > 4000 {
            break;
        }
    }
    out
}

fn attached_devices() -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for i in 0.. {
        let mut d = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut d, 0) }.as_bool() {
            break;
        }
        if (d.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP).0 != 0 {
            out.push((from_wide(&d.DeviceName), (d.StateFlags & windows::Win32::Graphics::Gdi::DISPLAY_DEVICE_PRIMARY_DEVICE).0 != 0));
        }
        if i > 32 {
            break;
        }
    }
    out
}

pub fn state() -> DisplaysState {
    let targets = targets();
    let bright = super::brightness::list();
    let monitors = attached_devices()
        .into_iter()
        .filter_map(|(device, primary)| {
            let dm = current_mode(&device)?;
            let (pos, orientation) = unsafe { (dm.Anonymous1.Anonymous2.dmPosition, dm.Anonymous1.Anonymous2.dmDisplayOrientation.0) };
            let portrait = orientation % 2 == 1;
            let all = modes(&device);
            // The driver lists modes in landscape terms; the current mode is already rotated.
            let (lw, lh) = if portrait { (dm.dmPelsHeight, dm.dmPelsWidth) } else { (dm.dmPelsWidth, dm.dmPelsHeight) };
            let resolutions = tidy_resolutions(&all.iter().map(|m| (m.0, m.1)).collect::<Vec<_>>(), portrait);
            let mut refreshes: Vec<u32> = all.iter().filter(|m| m.0 == lw && m.1 == lh && m.2 > 1).map(|m| m.2).collect();
            refreshes.sort_unstable_by(|a, b| b.cmp(a));
            refreshes.dedup();
            let target = targets.iter().find(|(d, _)| d.eq_ignore_ascii_case(&device)).map(|(_, t)| t);
            let internal = target.is_some_and(|t| t.internal);
            let b = bright.iter().find(|b| if internal { b.internal } else { b.id.starts_with(&format!("ddc:{device}:")) });
            Some(Monitor {
                name: target.map(|t| t.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| if internal { "Built-in display".into() } else { device.trim_start_matches(r"\\.\").to_string() }),
                internal,
                primary,
                x: pos.x,
                y: pos.y,
                width: dm.dmPelsWidth,
                height: dm.dmPelsHeight,
                refresh: dm.dmDisplayFrequency,
                orientation,
                resolutions,
                refreshes,
                hdr_supported: target.is_some_and(|t| t.hdr_supported),
                hdr_on: target.is_some_and(|t| t.hdr_on),
                brightness_id: b.map(|b| b.id.clone()),
                brightness: b.map(|b| b.percent),
                device,
            })
        })
        .collect();
    DisplaysState { monitors, topology: paths(QDC_DATABASE_CURRENT).1.map(topology_name).unwrap_or(""), pending: pending_seconds() }
}

// ------------------------------------------------------------------------------------------- changing

/// The undo for the last unconfirmed change: (its token, when it fires, what it runs).
type Undo = (u64, std::time::Instant, Box<dyn FnOnce() + Send>);
static PENDING: Mutex<Option<Undo>> = Mutex::new(None);
static TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn pending_seconds() -> u32 {
    PENDING.lock().as_ref().map_or(0, |(_, at, _)| at.saturating_duration_since(std::time::Instant::now()).as_secs() as u32 + 1)
}

/// Arms `undo` to run in `REVERT_AFTER` unless `confirm` comes first. A change made while one is pending keeps
/// the older undo (it goes back to the last confirmed layout).
fn arm(undo: Box<dyn FnOnce() + Send>) {
    let token = TOKEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    {
        let mut p = PENDING.lock();
        match p.as_mut() {
            Some((t, at, _)) => {
                *t = token;
                *at = std::time::Instant::now() + REVERT_AFTER;
            }
            None => *p = Some((token, std::time::Instant::now() + REVERT_AFTER, undo)),
        }
    }
    std::thread::spawn(move || {
        std::thread::sleep(REVERT_AFTER);
        let undo = {
            let mut p = PENDING.lock();
            if p.as_ref().is_some_and(|(t, _, _)| *t == token) { p.take().map(|(_, _, u)| u) } else { None }
        };
        if let Some(undo) = undo {
            undo();
            super::exit_log("display change not confirmed: undone");
        }
    });
}

/// Keeps the last change.
pub fn confirm() {
    PENDING.lock().take();
}

/// Undoes the last change now.
pub fn revert() {
    if let Some((_, _, undo)) = PENDING.lock().take() {
        undo();
    }
}

fn apply(device: &str, dm: &DEVMODEW, flags: CDS_TYPE) -> Result<(), String> {
    let w = wide(device);
    let r = unsafe { ChangeDisplaySettingsExW(PCWSTR(w.as_ptr()), Some(dm), None, flags, None) };
    if r == DISP_CHANGE_SUCCESSFUL { Ok(()) } else { Err(format!("the display refused this mode ({})", r.0)) }
}

fn restore_mode(device: String, old: DEVMODEW) -> Box<dyn FnOnce() + Send> {
    let old = SendMode(old);
    Box::new(move || {
        let mut dm = old.0;
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_DISPLAYORIENTATION;
        let _ = apply(&device, &dm, CDS_UPDATEREGISTRY);
    })
}

/// DEVMODEW holds no pointers: safe to move to the undo thread.
struct SendMode(DEVMODEW);
unsafe impl Send for SendMode {}

pub fn set_mode(device: &str, width: u32, height: u32, refresh: u32) -> Result<(), String> {
    let old = current_mode(device).ok_or("unknown display")?;
    let mut dm = old;
    dm.dmPelsWidth = width;
    dm.dmPelsHeight = height;
    dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
    if refresh > 0 {
        dm.dmDisplayFrequency = refresh;
        dm.dmFields |= DM_DISPLAYFREQUENCY;
    }
    apply(device, &dm, CDS_UPDATEREGISTRY)?;
    arm(restore_mode(device.to_string(), old));
    Ok(())
}

pub fn set_orientation(device: &str, orientation: u32) -> Result<(), String> {
    let old = current_mode(device).ok_or("unknown display")?;
    let mut dm = old;
    let was = unsafe { dm.Anonymous1.Anonymous2.dmDisplayOrientation.0 };
    let o = orientation % 4;
    if (was % 2) != (o % 2) {
        std::mem::swap(&mut dm.dmPelsWidth, &mut dm.dmPelsHeight);
    }
    dm.Anonymous1.Anonymous2.dmDisplayOrientation = DEVMODE_DISPLAY_ORIENTATION(o);
    dm.dmFields = DM_DISPLAYORIENTATION | DM_PELSWIDTH | DM_PELSHEIGHT;
    apply(device, &dm, CDS_UPDATEREGISTRY)?;
    arm(restore_mode(device.to_string(), old));
    Ok(())
}

fn topology_flag(name: &str) -> Option<SET_DISPLAY_CONFIG_FLAGS> {
    Some(match name {
        "extend" => SDC_TOPOLOGY_EXTEND,
        "clone" => SDC_TOPOLOGY_CLONE,
        "internal" => SDC_TOPOLOGY_INTERNAL,
        "external" => SDC_TOPOLOGY_EXTERNAL,
        _ => return None,
    })
}

fn set_topology_raw(name: &str) -> Result<(), String> {
    let flag = topology_flag(name).ok_or("unknown projection mode")?;
    let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | flag) };
    if r == 0 { Ok(()) } else { Err(format!("Windows refused the projection mode ({r})")) }
}

pub fn set_topology(name: &str) -> Result<(), String> {
    let old = paths(QDC_DATABASE_CURRENT).1.map(topology_name).unwrap_or("");
    set_topology_raw(name)?;
    if !old.is_empty() && old != name {
        let old = old.to_string();
        arm(Box::new(move || {
            let _ = set_topology_raw(&old);
        }));
    }
    Ok(())
}

fn set_primary_raw(device: &str) -> Result<(), String> {
    let devices = attached_devices();
    let current: Vec<(String, DEVMODEW)> = devices.iter().filter_map(|(d, _)| Some((d.clone(), current_mode(d)?))).collect();
    let target = current.iter().find(|(d, _)| d.eq_ignore_ascii_case(device)).ok_or("unknown display")?;
    let p = unsafe { target.1.Anonymous1.Anonymous2.dmPosition };
    let positions: Vec<(i32, i32)> = current.iter().map(|(_, dm)| unsafe { (dm.Anonymous1.Anonymous2.dmPosition.x, dm.Anonymous1.Anonymous2.dmPosition.y) }).collect();
    for ((d, dm), (x, y)) in current.iter().zip(shift_for_primary(&positions, p.x, p.y)) {
        let mut dm = *dm;
        dm.Anonymous1.Anonymous2.dmPosition.x = x;
        dm.Anonymous1.Anonymous2.dmPosition.y = y;
        dm.dmFields = DM_POSITION;
        let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
        if d.eq_ignore_ascii_case(device) {
            flags |= CDS_SET_PRIMARY;
        }
        apply(d, &dm, flags)?;
    }
    let r = unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
    if r == DISP_CHANGE_SUCCESSFUL { Ok(()) } else { Err(format!("Windows refused the main display ({})", r.0)) }
}

fn positions_now() -> Vec<(String, DEVMODEW)> {
    attached_devices().iter().filter_map(|(d, _)| Some((d.clone(), current_mode(d)?))).collect()
}

/// Moves each named display to its position (physical px), all in one change.
fn set_positions_raw(positions: &[(String, i32, i32)]) -> Result<(), String> {
    let current = positions_now();
    for (device, x, y) in positions {
        let (_, dm) = current.iter().find(|(d, _)| d.eq_ignore_ascii_case(device)).ok_or("unknown display")?;
        let mut dm = *dm;
        dm.Anonymous1.Anonymous2.dmPosition.x = *x;
        dm.Anonymous1.Anonymous2.dmPosition.y = *y;
        dm.dmFields = DM_POSITION;
        apply(device, &dm, CDS_UPDATEREGISTRY | CDS_NORESET)?;
    }
    let r = unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
    if r == DISP_CHANGE_SUCCESSFUL { Ok(()) } else { Err(format!("Windows refused the layout ({})", r.0)) }
}

/// Slides display `b` along the edge it shares with display `a` until `mark_b` on it meets `mark_a` (pixels along
/// that edge, each counted from its own display's top or left). Checked before anything is applied; undoes itself
/// after `REVERT_AFTER` unless confirmed, like every other layout change here.
pub fn align(a: &str, b: &str, mark_a: i32, mark_b: i32) -> Result<(), String> {
    use super::display_align::{Rect, plan};
    let current = positions_now();
    let primary_name = attached_devices().into_iter().find(|(_, p)| *p).map(|(d, _)| d).ok_or("no main display")?;
    let index = |name: &str| current.iter().position(|(d, _)| d.eq_ignore_ascii_case(name)).ok_or("unknown display".to_string());
    let layout: Vec<Rect> = current
        .iter()
        .map(|(_, dm)| unsafe { Rect { x: dm.Anonymous1.Anonymous2.dmPosition.x, y: dm.Anonymous1.Anonymous2.dmPosition.y, w: dm.dmPelsWidth as i32, h: dm.dmPelsHeight as i32 } })
        .collect();
    let next = plan(&layout, index(a)?, index(b)?, index(&primary_name)?, mark_a, mark_b)?;
    let before: Vec<(String, i32, i32)> = current.iter().zip(&layout).map(|((d, _), r)| (d.clone(), r.x, r.y)).collect();
    let after: Vec<(String, i32, i32)> = current.iter().zip(&next).map(|((d, _), r)| (d.clone(), r.x, r.y)).collect();
    if before == after {
        return Ok(());
    }
    set_positions_raw(&after)?;
    super::exit_log(&format!("display align: {after:?} (was {before:?})"));
    arm(Box::new(move || {
        let _ = set_positions_raw(&before);
    }));
    Ok(())
}

pub fn set_primary(device: &str) -> Result<(), String> {
    let old = attached_devices().into_iter().find(|(_, primary)| *primary).map(|(d, _)| d);
    set_primary_raw(device)?;
    if let Some(old) = old.filter(|o| !o.eq_ignore_ascii_case(device)) {
        arm(Box::new(move || {
            let _ = set_primary_raw(&old);
        }));
    }
    Ok(())
}

/// The active display configuration with its modes, as Windows hands it out.
fn active_config() -> Option<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).ok().ok()?;
        let mut p = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut m = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, p.as_mut_ptr(), &mut nm, m.as_mut_ptr(), None).ok().ok()?;
        p.truncate(np as usize);
        m.truncate(nm as usize);
        Some((p, m))
    }
}

fn apply_config(paths: &[DISPLAYCONFIG_PATH_INFO], modes: &[DISPLAYCONFIG_MODE_INFO]) -> i32 {
    unsafe { SetDisplayConfig(Some(paths), Some(modes), SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES | SDC_SAVE_TO_DATABASE) }
}

/// Path and mode records hold no pointers: safe to move to the undo thread.
struct SendConfig(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>);
unsafe impl Send for SendConfig {}

/// Index of the path that drives `device`'s monitor, among `paths`.
pub fn path_index(paths: &[(LUID, u32)], adapter: LUID, id: u32) -> Option<usize> {
    paths.iter().position(|(a, i)| a.LowPart == adapter.LowPart && a.HighPart == adapter.HighPart && *i == id)
}

/// Turns one monitor off as a Windows display (build 105, the BetterDisplay « disconnect » idea): the desktop
/// shrinks to the other screens, the monitor itself stays plugged in. Undone in `REVERT_AFTER` unless kept, and
/// the undo puts the whole previous layout back (falling back to « Extend » if Windows refuses it).
pub fn detach(device: &str) -> Result<(), String> {
    let targets = targets();
    let t = targets.iter().find(|(d, _)| d.eq_ignore_ascii_case(device)).map(|(_, t)| t).ok_or("unknown display")?;
    let (paths, modes) = active_config().ok_or("Windows did not give its display layout")?;
    if paths.len() < 2 {
        return Err("this is the only screen".into());
    }
    let keys: Vec<(LUID, u32)> = paths.iter().map(|p| (p.targetInfo.adapterId, p.targetInfo.id)).collect();
    let i = path_index(&keys, t.adapter, t.id).ok_or("unknown display")?;
    let mut rest = paths.clone();
    rest.remove(i);
    let r = apply_config(&rest, &modes);
    if r != 0 {
        return Err(format!("Windows refused to turn this screen off ({r})"));
    }
    super::exit_log(&format!("display {device}: disconnected"));
    let saved = SendConfig(paths, modes);
    arm(Box::new(move || {
        let saved = saved;
        if apply_config(&saved.0, &saved.1) != 0 {
            let _ = set_topology_raw("extend");
        }
    }));
    Ok(())
}

pub fn set_hdr(device: &str, on: bool) -> Result<(), String> {
    let targets = targets();
    let t = targets.iter().find(|(d, _)| d.eq_ignore_ascii_case(device)).map(|(_, t)| t).ok_or("unknown display")?;
    if !t.hdr_supported {
        return Err("this display does not support HDR".into());
    }
    let mut set = DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE {
        header: header(DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, std::mem::size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>(), t.adapter, t.id),
        ..Default::default()
    };
    set.Anonymous.value = on as u32;
    let r = unsafe { DisplayConfigSetDeviceInfo(&set.header) };
    if r == 0 { Ok(()) } else { Err(format!("Windows refused HDR ({r})")) }
}

#[cfg(test)]
mod tests {
    use super::{path_index, shift_for_primary, tidy_resolutions};
    use windows::Win32::Foundation::LUID;

    #[test]
    fn path_found_by_adapter_and_target() {
        let a = LUID { LowPart: 7, HighPart: 0 };
        let b = LUID { LowPart: 9, HighPart: 0 };
        let keys = [(a, 1), (a, 2), (b, 1)];
        assert_eq!(path_index(&keys, a, 2), Some(1));
        assert_eq!(path_index(&keys, b, 1), Some(2));
        assert_eq!(path_index(&keys, b, 2), None);
    }

    #[test]
    fn resolutions_sorted_unique_and_rotated() {
        let modes = [(1920, 1080), (2560, 1440), (1920, 1080), (1280, 720)];
        assert_eq!(tidy_resolutions(&modes, false), vec![[2560, 1440], [1920, 1080], [1280, 720]]);
        assert_eq!(tidy_resolutions(&modes, true)[0], [1440, 2560]);
    }

    #[test]
    fn primary_moves_to_origin_and_keeps_layout() {
        let p = [(0, 0), (2560, 0), (-1920, 200)];
        assert_eq!(shift_for_primary(&p, 2560, 0), vec![(-2560, 0), (0, 0), (-4480, 200)]);
    }
}
