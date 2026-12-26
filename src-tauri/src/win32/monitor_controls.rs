//! External monitor controls over DDC/CI beyond brightness (build 104, the BetterDisplay / Twinkle Tray / Monitorian
//! ideas Richard approved on 2026-12-12): contrast (VCP 0x12), input source (VCP 0x60, the choices read from the
//! monitor's own capabilities string), and a day / night brightness schedule for every screen.
//!
//! The schedule only acts when its phase changes (and once at start), so a brightness he sets by hand stays until
//! the next morning or evening.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use super::brightness;

const VCP_CONTRAST: u8 = 0x12;
const VCP_INPUT: u8 = 0x60;
const SCHEDULE_KEY: &str = "brightness_schedule";

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Input {
    pub code: u8,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    /// 0..=100, `None` when the monitor does not report it.
    pub contrast: Option<u32>,
    /// The current input's code.
    pub input: Option<u8>,
    /// Inputs the monitor says it has (empty: unknown, no switching offered).
    pub inputs: Vec<Input>,
}

/// MCCS input source names (VCP 0x60). 0x1B is the USB-C value Dell and others use.
pub fn input_name(code: u8) -> String {
    match code {
        0x01 => "VGA".into(),
        0x02 => "VGA 2".into(),
        0x03 => "DVI".into(),
        0x04 => "DVI 2".into(),
        0x0F => "DisplayPort".into(),
        0x10 => "DisplayPort 2".into(),
        0x11 => "HDMI".into(),
        0x12 => "HDMI 2".into(),
        0x13 => "HDMI 3".into(),
        0x19 | 0x1B => "USB-C".into(),
        0x1A => "USB-C 2".into(),
        other => format!("Input 0x{other:02X}"),
    }
}

/// The input codes listed for VCP 60 in a capabilities string: `…vcp(02 10 12 60(0F 11 12) AC…)…` → [0x0F, 0x11, 0x12].
pub fn parse_inputs(caps: &str) -> Vec<u8> {
    let lower = caps.to_ascii_lowercase();
    let Some(start) = lower.find("vcp(") else { return Vec::new() };
    let body = &caps[start + 4..];
    let bytes = body.as_bytes();
    let (mut depth, mut i) = (0i32, 0usize);
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                if depth == 0 {
                    break; // end of vcp(...)
                }
                depth -= 1;
            }
            _ if depth == 0 => {
                // A code at the top level of vcp(...): two hex digits, maybe followed by its value list.
                if i + 2 <= bytes.len() && body[i..i + 2].eq_ignore_ascii_case("60") && (i == 0 || !bytes[i - 1].is_ascii_hexdigit()) {
                    let rest = body[i + 2..].trim_start();
                    if let Some(list) = rest.strip_prefix('(') {
                        let end = list.find(')').unwrap_or(list.len());
                        let mut codes: Vec<u8> = list[..end].split_whitespace().filter_map(|h| u8::from_str_radix(h, 16).ok()).filter(|c| *c != 0).collect();
                        codes.dedup();
                        return codes;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    Vec::new()
}

/// Inputs per monitor id: the capabilities string is slow to read and does not change.
static INPUTS: LazyLock<Mutex<HashMap<String, Vec<u8>>>> = LazyLock::new(Default::default);

pub fn details(id: &str) -> Result<Details, String> {
    let cached = INPUTS.lock().get(id).cloned();
    brightness::with_ddc(id, |m| {
        let contrast = brightness::vcp_get(m, VCP_CONTRAST).filter(|(_, max)| *max > 0).map(|(cur, max)| brightness::to_percent(0, cur, max));
        let input = brightness::vcp_get(m, VCP_INPUT).map(|(cur, _)| (cur & 0xFF) as u8).filter(|c| *c != 0);
        let codes = match cached {
            Some(c) => c,
            None => {
                let c = brightness::capabilities(m).map(|s| parse_inputs(&s)).unwrap_or_default();
                INPUTS.lock().insert(id.to_string(), c.clone());
                c
            }
        };
        let mut inputs: Vec<Input> = codes.iter().map(|&code| Input { code, name: input_name(code) }).collect();
        // The current input is always offered, even when the capabilities string forgot it.
        if let Some(cur) = input.filter(|c| !codes.contains(c)).filter(|_| !codes.is_empty()) {
            inputs.insert(0, Input { code: cur, name: input_name(cur) });
        }
        Ok(Details { contrast, input, inputs })
    })
}

pub fn set_contrast(id: &str, percent: u32) -> Result<(), String> {
    brightness::with_ddc(id, |m| {
        let (_, max) = brightness::vcp_get(m, VCP_CONTRAST).filter(|(_, max)| *max > 0).ok_or("this monitor does not report its contrast")?;
        brightness::vcp_set(m, VCP_CONTRAST, brightness::from_percent(0, max, percent))
    })
}

pub fn set_input(id: &str, code: u8) -> Result<(), String> {
    if code == 0 {
        return Err("no such input".into());
    }
    crate::win32::exit_log(&format!("monitor {id}: input -> {}", input_name(code)));
    brightness::with_ddc(id, |m| brightness::vcp_set(m, VCP_INPUT, u32::from(code)))
}

// ------------------------------------------------------------------------------------------------ schedule

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Schedule {
    pub on: bool,
    /// "HH:MM", local time.
    pub day_at: String,
    pub day: u32,
    pub night_at: String,
    pub night: u32,
}

impl Default for Schedule {
    fn default() -> Self {
        Schedule { on: false, day_at: "07:30".into(), day: 80, night_at: "20:30".into(), night: 35 }
    }
}

fn minutes(hhmm: &str) -> Option<u32> {
    let (h, m) = hhmm.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// The brightness the schedule wants at `now` (minutes since midnight), or `None` when off or malformed.
pub fn wanted(s: &Schedule, now: u32) -> Option<u32> {
    if !s.on {
        return None;
    }
    let (day, night) = (minutes(&s.day_at)?, minutes(&s.night_at)?);
    if day == night {
        return None;
    }
    let in_day = if day < night { now >= day && now < night } else { now >= day || now < night };
    Some(if in_day { s.day } else { s.night }.min(100))
}

pub fn schedule(app: &AppHandle) -> Schedule {
    app.state::<crate::AppState>().db.kv_get(SCHEDULE_KEY).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

static LAST_APPLIED: Mutex<Option<u32>> = Mutex::new(None);

pub fn set_schedule(app: &AppHandle, s: Schedule) -> Result<Schedule, String> {
    if s.on && (minutes(&s.day_at).is_none() || minutes(&s.night_at).is_none()) {
        return Err("times are HH:MM".into());
    }
    let s = Schedule { day: s.day.min(100), night: s.night.min(100), ..s };
    app.state::<crate::AppState>().db.kv_set(SCHEDULE_KEY, &serde_json::to_string(&s).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    // A new schedule applies now.
    *LAST_APPLIED.lock() = None;
    Ok(s)
}

fn apply_all(percent: u32) {
    for d in brightness::list() {
        let _ = brightness::set(&d.id, percent);
    }
}

/// Checks once a minute; acts only when the wanted brightness changes (a phase boundary, a new schedule, or start).
pub fn start(app: AppHandle) {
    std::thread::Builder::new()
        .name("lucent-bright-schedule".into())
        .spawn(move || loop {
            let s = schedule(&app);
            let now = {
                use chrono::Timelike;
                let t = chrono::Local::now();
                t.hour() * 60 + t.minute()
            };
            match wanted(&s, now) {
                Some(p) if *LAST_APPLIED.lock() != Some(p) => {
                    *LAST_APPLIED.lock() = Some(p);
                    apply_all(p);
                }
                None => *LAST_APPLIED.lock() = None,
                _ => {}
            }
            std::thread::sleep(Duration::from_secs(60));
        })
        .ok();
}

// ------------------------------------------------------------------------------------------------ profiles

/// Build 152 (Richard picked monitor profiles, 2026-12-14): the brightness and contrast of every screen, remembered
/// once for the desk and once for away, and put back when he docks or undocks. The input source is left out on
/// purpose: switching it takes the picture away from this computer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedScreen {
    pub id: String,
    pub name: String,
    pub brightness: u32,
    pub contrast: Option<u32>,
}

fn profile_key(slot: &str) -> String {
    format!("monitor_profile_{}", if slot == "away" { "away" } else { "desk" })
}

/// Pure: which present screen (id) gets which saved values. By id; else by name when that name is on exactly one
/// present screen and no saved entry claims that screen by id (Windows renumbers displays between docks).
pub fn profile_plan(saved: &[SavedScreen], present: &[(String, String)]) -> Vec<(String, u32, Option<u32>)> {
    let by_id = |s: &SavedScreen| present.iter().find(|(id, _)| *id == s.id);
    saved
        .iter()
        .filter_map(|s| {
            let hit = by_id(s).or_else(|| {
                let mut same = present.iter().filter(|(id, name)| !s.name.is_empty() && *name == s.name && !saved.iter().any(|o| o.id == *id));
                let first = same.next()?;
                same.next().is_none().then_some(first)
            })?;
            Some((hit.0.clone(), s.brightness.min(100), s.contrast.map(|c| c.min(100))))
        })
        .collect()
}

pub fn profile_save(db: &crate::storage::db::Db, slot: &str) -> Result<usize, String> {
    let screens: Vec<SavedScreen> = brightness::list()
        .into_iter()
        .map(|d| {
            let contrast = if d.internal { None } else { details(&d.id).ok().and_then(|x| x.contrast) };
            SavedScreen { id: d.id, name: d.name, brightness: d.percent, contrast }
        })
        .collect();
    if screens.is_empty() {
        return Err("no screen reports its brightness".into());
    }
    db.kv_set(&profile_key(slot), &serde_json::to_string(&screens).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    crate::win32::exit_log(&format!("monitor profile: saved {} screens ({})", screens.len(), if slot == "away" { "away" } else { "desk" }));
    Ok(screens.len())
}

static LAST_AUTO: Mutex<Option<(String, std::time::Instant)>> = Mutex::new(None);

/// Returns (screens set, screens saved). `auto`: asked by the bar on docking or undocking; every bar window asks, so
/// only the first within ten seconds acts, and a slot never saved is not an error.
pub fn profile_apply(db: &crate::storage::db::Db, slot: &str, auto: bool) -> Result<(usize, usize), String> {
    if auto {
        let mut last = LAST_AUTO.lock();
        if last.as_ref().is_some_and(|(s, at)| s == slot && at.elapsed() < Duration::from_secs(10)) {
            return Ok((0, 0));
        }
        *last = Some((slot.to_string(), std::time::Instant::now()));
    }
    let Some(saved) = db.kv_get(&profile_key(slot)).and_then(|j| serde_json::from_str::<Vec<SavedScreen>>(&j).ok()) else {
        return if auto { Ok((0, 0)) } else { Err("nothing remembered for this yet".into()) };
    };
    let present: Vec<(String, String)> = brightness::list().into_iter().map(|d| (d.id, d.name)).collect();
    let plan = profile_plan(&saved, &present);
    let mut done = 0;
    for (id, percent, contrast) in &plan {
        if brightness::set(id, *percent).is_ok() {
            done += 1;
        }
        if let Some(c) = contrast {
            let _ = set_contrast(id, *c);
        }
    }
    crate::win32::exit_log(&format!(
        "monitor profile: set {done} of {} saved screens ({}{})",
        saved.len(),
        if slot == "away" { "away" } else { "desk" },
        if auto { ", on its own" } else { "" }
    ));
    Ok((done, saved.len()))
}

#[cfg(test)]
mod tests {
    use super::{SavedScreen, Schedule, input_name, parse_inputs, profile_plan, wanted};

    #[test]
    fn a_profile_finds_its_screens_by_id_then_by_name() {
        let saved = |id: &str, name: &str, b: u32| SavedScreen { id: id.into(), name: name.into(), brightness: b, contrast: Some(60) };
        let p = |id: &str, name: &str| (id.to_string(), name.to_string());
        let profile = [saved("internal", "", 40), saved("ddc:1:0", "DELL U2723QE", 70), saved("ddc:2:0", "LG HDR", 55)];
        // Same ids.
        assert_eq!(profile_plan(&profile, &[p("internal", ""), p("ddc:1:0", "DELL U2723QE")]), vec![("internal".to_string(), 40, Some(60)), ("ddc:1:0".to_string(), 70, Some(60))]);
        // Renumbered after a re-dock: found by name.
        assert_eq!(profile_plan(&profile, &[p("ddc:5:0", "LG HDR")]), vec![("ddc:5:0".to_string(), 55, Some(60))]);
        // Two present screens with one name: no guess. A screen another entry owns by id is not taken by name.
        assert!(profile_plan(&[saved("ddc:9:0", "DELL", 70)], &[p("ddc:1:0", "DELL"), p("ddc:2:0", "DELL")]).is_empty());
        assert_eq!(profile_plan(&[saved("ddc:1:0", "DELL", 70), saved("ddc:9:0", "DELL", 30)], &[p("ddc:1:0", "DELL")]), vec![("ddc:1:0".to_string(), 70, Some(60))]);
        // Values are clamped.
        assert_eq!(profile_plan(&[saved("internal", "", 250)], &[p("internal", "")]), vec![("internal".to_string(), 100, Some(60))]);
    }

    #[test]
    fn inputs_come_from_the_capabilities_string() {
        let dell = "(prot(monitor)type(LCD)model(U2723QE)cmds(01 02 03 07 0C E3 F3)vcp(02 04 05 08 10 12 14(01 04 05 06 08 09 0B 0C) 16 18 1A 52 60(1B 0F 11 12) AA(01 02 04) AC AE B2 B6 C6 C8 C9 D6(01 04 05) DC(00 03 05) DF E0 E1 E2(00 1D 02) F0(0C) F1 F2 FD)mswhql(1)asset_eep(40)mccs_ver(2.1))";
        assert_eq!(parse_inputs(dell), vec![0x1B, 0x0F, 0x11, 0x12]);
        // "60" inside another code's value list is not VCP 60.
        assert_eq!(parse_inputs("vcp(10 14(05 60 08) 12)"), Vec::<u8>::new());
        assert_eq!(parse_inputs("vcp(10 12 60 ( 0f 11 ) )"), vec![0x0F, 0x11]);
        assert_eq!(parse_inputs("no vcp here"), Vec::<u8>::new());
        assert_eq!(input_name(0x11), "HDMI");
        assert_eq!(input_name(0x1B), "USB-C");
        assert_eq!(input_name(0x30), "Input 0x30");
    }

    #[test]
    fn schedule_picks_day_or_night() {
        let s = Schedule { on: true, day_at: "07:30".into(), day: 80, night_at: "20:30".into(), night: 35 };
        assert_eq!(wanted(&s, 7 * 60 + 29), Some(35));
        assert_eq!(wanted(&s, 7 * 60 + 30), Some(80));
        assert_eq!(wanted(&s, 20 * 60 + 29), Some(80));
        assert_eq!(wanted(&s, 20 * 60 + 30), Some(35));
        // Night shift: day starts in the evening.
        let n = Schedule { day_at: "22:00".into(), night_at: "06:00".into(), ..s.clone() };
        assert_eq!(wanted(&n, 23 * 60), Some(80));
        assert_eq!(wanted(&n, 3 * 60), Some(80));
        assert_eq!(wanted(&n, 12 * 60), Some(35));
        assert_eq!(wanted(&Schedule { on: false, ..s.clone() }, 600), None);
        assert_eq!(wanted(&Schedule { day_at: "25:00".into(), ..s.clone() }, 600), None);
        assert_eq!(wanted(&Schedule { night_at: "07:30".into(), ..s }, 600), None);
    }
}
