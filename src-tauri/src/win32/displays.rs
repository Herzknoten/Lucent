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
    if r != DISP_CHANGE_SUCCESSFUL {
        return Err(format!("Windows refused the layout ({})", r.0));
    }
    save_to_database();
    Ok(())
}

/// Writes the arrangement that is live now into Windows' own display database, the one it applies by itself when
/// this set of monitors comes back (build 196; Richard, 2026-12-20: after every sleep his monitors reconnect and the
/// second one was back at the top). The positions above go through the per-device settings; whether those reach
/// that database is not something to rely on, so the live configuration is handed back to Windows with « save ».
/// Nothing moves: it is what is on screen already. Herzbar's own restore stays as the backup.
fn save_to_database() {
    let Some((paths, modes)) = active_config() else {
        super::exit_log("display layout: not saved to Windows display database (the live configuration could not be read)");
        return;
    };
    let r = unsafe { SetDisplayConfig(Some(&paths), Some(&modes), SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_SAVE_TO_DATABASE) };
    if r == 0 {
        super::exit_log(&format!("display layout: saved to Windows display database ({} display(s))", paths.len()));
    } else {
        super::exit_log(&format!("display layout: not saved to Windows display database (code {r})"));
    }
}

fn layout_now() -> (Vec<(String, DEVMODEW)>, Vec<super::display_align::Rect>) {
    let current = positions_now();
    let layout = current
        .iter()
        .map(|(_, dm)| unsafe {
            super::display_align::Rect { x: dm.Anonymous1.Anonymous2.dmPosition.x, y: dm.Anonymous1.Anonymous2.dmPosition.y, w: dm.dmPelsWidth as i32, h: dm.dmPelsHeight as i32 }
        })
        .collect();
    (current, layout)
}

/// What the page needs to draw the lining-up controls for a pair.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignPair {
    /// The pointer crosses sideways (marks are heights) or up and down (marks are x positions).
    pub sideways: bool,
    /// How far each mark can go: the length of that display's edge.
    pub len_a: i32,
    pub len_b: i32,
    pub mark_a: i32,
    pub mark_b: i32,
    /// The two guide lines to show (x, y, w, h), physical px.
    pub lines: [[i32; 4]; 2],
}

/// The pair's shared edge and the guide lines for these marks (`None` marks: the middle of what they share now).
pub fn align_pair(a: &str, b: &str, marks: Option<(i32, i32)>) -> Result<AlignPair, String> {
    use super::display_align::{guides, side_of, start_marks};
    let (current, layout) = layout_now();
    let index = |name: &str| current.iter().position(|(d, _)| d.eq_ignore_ascii_case(name)).ok_or("unknown display".to_string());
    let (ra, rb) = (layout[index(a)?], layout[index(b)?]);
    let side = side_of(ra, rb).ok_or("these two displays do not share an edge")?;
    let (len_a, len_b) = if side.sideways() { (ra.h, rb.h) } else { (ra.w, rb.w) };
    let (mark_a, mark_b) = marks.unwrap_or_else(|| start_marks(ra, rb, side));
    let (mark_a, mark_b) = (mark_a.clamp(0, len_a - 1), mark_b.clamp(0, len_b - 1));
    // Thicker on a denser screen, so both lines look about as thick: 1/360 of the display's short side.
    let thick = (ra.w.min(ra.h).min(rb.w.min(rb.h)) / 360).max(3);
    let lines = guides(ra, rb, side, mark_a, mark_b, thick).map(|r| [r.x, r.y, r.w, r.h]);
    Ok(AlignPair { sideways: side.sideways(), len_a, len_b, mark_a, mark_b, lines })
}

/// One remembered display: by name and size (the GDI device name changes with the port).
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct SavedDisplay {
    pub name: String,
    pub w: i32,
    pub h: i32,
    pub x: i32,
    pub y: i32,
}

/// The set of displays a saved layout is for, in any order.
pub fn layout_key(displays: &[SavedDisplay]) -> String {
    let mut ids: Vec<String> = displays.iter().map(|d| format!("{}@{}x{}", d.name.trim().to_ascii_lowercase(), d.w, d.h)).collect();
    ids.sort();
    ids.join("|")
}

/// Where each current display goes under `saved`, or `None` when the saved layout is for other displays, two of
/// them cannot be told apart, or it is what is there already.
pub fn restore_plan(now: &[(String, SavedDisplay)], saved: &[SavedDisplay]) -> Option<Vec<(String, i32, i32)>> {
    let current: Vec<SavedDisplay> = now.iter().map(|(_, d)| d.clone()).collect();
    if layout_key(&current) != layout_key(saved) {
        return None;
    }
    let same = |a: &SavedDisplay, b: &SavedDisplay| a.name.trim().eq_ignore_ascii_case(b.name.trim()) && a.w == b.w && a.h == b.h;
    let mut out = Vec::new();
    for (device, d) in now {
        let mut matches = saved.iter().filter(|s| same(s, d));
        let s = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        out.push((device.clone(), s.x, s.y));
    }
    let unchanged = now.iter().zip(&out).all(|((_, d), (_, x, y))| d.x == *x && d.y == *y);
    (!unchanged).then_some(out)
}

/// The displays as they are, for saving and for comparing with a saved layout.
pub fn layout_snapshot() -> Vec<(String, SavedDisplay)> {
    let names = state().monitors;
    let (current, layout) = layout_now();
    current
        .iter()
        .zip(layout)
        .map(|((device, _), r)| {
            let name = names.iter().find(|m| m.device.eq_ignore_ascii_case(device)).map(|m| m.name.clone()).unwrap_or_else(|| device.clone());
            (device.clone(), SavedDisplay { name, w: r.w, h: r.h, x: r.x, y: r.y })
        })
        .collect()
}

/// The connected displays (GDI device, then name, size and place), without the brightness and mode queries of
/// `state()`: cheap enough to ask every few seconds (setup_layouts.rs). Names are picked the way `state()` picks them.
pub fn setup_snapshot_devices() -> Vec<(String, SavedDisplay)> {
    let targets = targets();
    let (current, layout) = layout_now();
    current
        .iter()
        .zip(layout)
        .map(|((device, _), r)| {
            let target = targets.iter().find(|(d, _)| d.eq_ignore_ascii_case(device)).map(|(_, t)| t);
            let internal = target.is_some_and(|t| t.internal);
            let name = target.map(|t| t.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| if internal { "Built-in display".into() } else { device.trim_start_matches(r"\\.\").to_string() });
            (device.clone(), SavedDisplay { name, w: r.w, h: r.h, x: r.x, y: r.y })
        })
        .collect()
}

pub fn setup_snapshot() -> Vec<SavedDisplay> {
    setup_snapshot_devices().into_iter().map(|(_, d)| d).collect()
}

/// True while a display change waits for « Keep » (its undo is armed): nothing else should move the displays.
pub fn change_pending() -> bool {
    PENDING.lock().is_some()
}

/// The kept layout is the live one: hand it to Windows' display database once per run and per set of displays, so
/// a layout kept before build 196 gets there too. False when these displays do not sit as `saved` says.
pub fn persist_kept(saved: &[SavedDisplay]) -> bool {
    static DONE: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
    let now = setup_snapshot_devices();
    let live: Vec<SavedDisplay> = now.iter().map(|(_, d)| d.clone()).collect();
    let key = layout_key(&live);
    if key != layout_key(saved) || restore_plan(&now, saved).is_some() || change_pending() {
        return false;
    }
    let mut done = DONE.lock();
    if !done.contains(&key) {
        done.push(key);
        drop(done);
        save_to_database();
    }
    true
}

/// Pure. « DELL U2720QM y 0 -> -884 » for each display a restore moves.
pub fn moves_text(now: &[(String, SavedDisplay)], after: &[(String, i32, i32)]) -> String {
    let parts: Vec<String> = now
        .iter()
        .zip(after)
        .filter(|((_, d), (_, x, y))| d.x != *x || d.y != *y)
        .map(|((_, d), (_, x, y))| {
            let mut bits = Vec::new();
            if d.x != *x {
                bits.push(format!("x {} -> {x}", d.x));
            }
            if d.y != *y {
                bits.push(format!("y {} -> {y}", d.y));
            }
            format!("{} {}", d.name.trim(), bits.join(", "))
        })
        .collect();
    parts.join("; ")
}

/// True when these displays do not sit as the layout he kept says (and it is for them).
pub fn kept_differs(saved: &[SavedDisplay]) -> bool {
    !change_pending() && restore_plan(&setup_snapshot_devices(), saved).is_some()
}

/// Puts a layout he kept back for good, by itself (build 194; Richard, 2026-12-20: after a restart or the monitors
/// dropping off, the second screen was back at the top and he had to line it up again). No undo is armed: this is
/// the layout he confirmed. `Ok(None)`: it is in place already, or is for other displays. Refused while another
/// display change waits for « Keep ».
pub fn restore_kept(saved: &[SavedDisplay]) -> Result<Option<String>, String> {
    use super::display_align::{Rect, problem};
    if change_pending() {
        return Ok(None);
    }
    let now = setup_snapshot_devices();
    let Some(after) = restore_plan(&now, saved) else { return Ok(None) };
    let rects: Vec<Rect> = now.iter().zip(&after).map(|((_, d), (_, x, y))| Rect { x: *x, y: *y, w: d.w, h: d.h }).collect();
    if let Some(why) = problem(&rects) {
        return Err(why.to_string());
    }
    let text = moves_text(&now, &after);
    set_positions_raw(&after)?;
    Ok(Some(text))
}

/// Pure. The layout after placing displays where the diagram has them: `places` are (device, x, y) for the ones that
/// moved, the rest stay; everything is then shifted so the main display (the one at 0,0 now) is at 0,0 again, as
/// Windows requires. `None` when nothing would move.
pub fn arrange_plan(now: &[(String, SavedDisplay)], places: &[(String, i32, i32)]) -> Option<Vec<(String, i32, i32)>> {
    let mut after: Vec<(String, i32, i32)> = now
        .iter()
        .map(|(dev, d)| places.iter().find(|(p, _, _)| p == dev).map_or((dev.clone(), d.x, d.y), |(_, x, y)| (dev.clone(), *x, *y)))
        .collect();
    let main = now.iter().position(|(_, d)| d.x == 0 && d.y == 0).unwrap_or(0);
    let (dx, dy) = after.get(main).map_or((0, 0), |m| (m.1, m.2));
    for a in &mut after {
        a.1 -= dx;
        a.2 -= dy;
    }
    now.iter().zip(&after).any(|((_, d), (_, x, y))| d.x != *x || d.y != *y).then_some(after)
}

/// « Arrange displays » (build 213; Richard, 2026-12-18: a Windows equivalent of Dispa in Herzbar): the displays go
/// where he dragged them in the diagram. Checked like every layout (no overlap, none left apart), and undone after
/// `REVERT_AFTER` unless he keeps it.
pub fn arrange(places: &[(String, i32, i32)]) -> Result<(), String> {
    use super::display_align::{Rect, problem};
    if change_pending() {
        return Err("keep or undo the last display change first".into());
    }
    let now = setup_snapshot_devices();
    let after = arrange_plan(&now, places).ok_or("the displays already sit this way")?;
    let rects: Vec<Rect> = now.iter().zip(&after).map(|((_, d), (_, x, y))| Rect { x: *x, y: *y, w: d.w, h: d.h }).collect();
    if let Some(why) = problem(&rects) {
        return Err(why.to_string());
    }
    let before: Vec<(String, i32, i32)> = now.iter().map(|(dev, d)| (dev.clone(), d.x, d.y)).collect();
    set_positions_raw(&after)?;
    super::exit_log(&format!("display layout arranged: {}", moves_text(&now, &after)));
    arm(Box::new(move || {
        let _ = set_positions_raw(&before);
    }));
    Ok(())
}

/// Puts a saved layout back (checked, and undone after `REVERT_AFTER` unless confirmed).
pub fn restore(saved: &[SavedDisplay]) -> Result<(), String> {
    use super::display_align::{Rect, problem};
    let now = layout_snapshot();
    let after = restore_plan(&now, saved).ok_or("the saved layout is for other displays, or is already in place")?;
    let rects: Vec<Rect> = now.iter().zip(&after).map(|((_, d), (_, x, y))| Rect { x: *x, y: *y, w: d.w, h: d.h }).collect();
    if let Some(why) = problem(&rects) {
        return Err(why.to_string());
    }
    let before: Vec<(String, i32, i32)> = now.iter().map(|(dev, d)| (dev.clone(), d.x, d.y)).collect();
    set_positions_raw(&after)?;
    super::exit_log(&format!("display layout restored: {after:?} (was {before:?})"));
    arm(Box::new(move || {
        let _ = set_positions_raw(&before);
    }));
    Ok(())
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
    use super::{SavedDisplay, restore_plan};
    use windows::Win32::Foundation::LUID;

    #[test]
    fn a_restore_says_which_display_moved_and_how() {
        let d = |name: &str, x: i32, y: i32| SavedDisplay { name: name.into(), w: 100, h: 100, x, y };
        let now = vec![("D1".to_string(), d("AW3423DWF", 0, 0)), ("D2".to_string(), d("DELL U2720QM", 3440, 0))];
        let after = vec![("D1".to_string(), 0, 0), ("D2".to_string(), 3440, -884)];
        assert_eq!(super::moves_text(&now, &after), "DELL U2720QM y 0 -> -884");
        let both = vec![("D1".to_string(), 0, 0), ("D2".to_string(), 3450, -10)];
        assert_eq!(super::moves_text(&now, &both), "DELL U2720QM x 3440 -> 3450, y 0 -> -10");
    }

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

    #[test]
    fn a_saved_layout_goes_back_only_onto_the_same_displays() {
        let d = |name: &str, w, h, x, y| SavedDisplay { name: name.into(), w, h, x, y };
        let saved = vec![d("Laptop", 2560, 1600, 0, 0), d("DELL U2725QE", 3840, 2160, 2560, -700)];
        // Same two displays on other ports and in another order, the monitor back at the top.
        let now = vec![("\\\\.\\DISPLAY5".to_string(), d("dell u2725qe", 3840, 2160, 2560, 0)), ("\\\\.\\DISPLAY1".to_string(), d("Laptop", 2560, 1600, 0, 0))];
        assert_eq!(restore_plan(&now, &saved), Some(vec![("\\\\.\\DISPLAY5".to_string(), 2560, -700), ("\\\\.\\DISPLAY1".to_string(), 0, 0)]));
        // Already in place: nothing to do.
        let there = vec![("a".to_string(), saved[0].clone()), ("b".to_string(), saved[1].clone())];
        assert_eq!(restore_plan(&there, &saved), None);
        // Another monitor, or one more: not this layout.
        assert_eq!(restore_plan(&[("a".to_string(), d("Laptop", 2560, 1600, 0, 0)), ("b".to_string(), d("AW3423DWF", 3440, 1440, 2560, 0))], &saved), None);
        assert_eq!(restore_plan(&[("a".to_string(), d("Laptop", 2560, 1600, 0, 0))], &saved), None);
        // Two displays that cannot be told apart: left alone.
        let twins = vec![d("U2720QM", 3840, 2160, 0, 0), d("U2720QM", 3840, 2160, 3840, 300)];
        let now = vec![("a".to_string(), d("U2720QM", 3840, 2160, 0, 0)), ("b".to_string(), d("U2720QM", 3840, 2160, 3840, 0))];
        assert_eq!(restore_plan(&now, &twins), None);
    }

    #[test]
    fn arranged_displays_keep_the_main_one_at_the_origin() {
        let d = |name: &str, w, h, x, y| SavedDisplay { name: name.into(), w, h, x, y };
        let now = vec![("D1".to_string(), d("aw", 3440, 1440, 0, 0)), ("D2".to_string(), d("dell", 2160, 3840, 3440, 0))];
        // The second display dragged up by 884 px: only it moves.
        assert_eq!(super::arrange_plan(&now, &[("D2".into(), 3440, -884)]), Some(vec![("D1".into(), 0, 0), ("D2".into(), 3440, -884)]));
        // The main display dragged to the right of the other one: the other ends up at negative x, main stays at 0,0.
        assert_eq!(super::arrange_plan(&now, &[("D1".into(), 5600, 0)]), Some(vec![("D1".into(), 0, 0), ("D2".into(), -2160, 0)]));
        // Nothing moved, or an unknown device: no change to apply.
        assert_eq!(super::arrange_plan(&now, &[("D2".into(), 3440, 0)]), None);
        assert_eq!(super::arrange_plan(&now, &[("D9".into(), 1, 1)]), None);
    }
}
