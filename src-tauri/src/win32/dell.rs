//! Dell Optimizer's settings for the control center's Power page (Richard, 2026-12-10: « the sixth slot … change both
//! Windows power settings and also the Dell Optimizer settings »). Dell's CLI (`do-cli.exe`) needs administrator
//! rights even to read, so every read or change is one elevated run (one UAC prompt, ShellExecute « runas »): no
//! elevated helper stays behind, nothing is scheduled, nothing is polled. Its output goes through a file in this
//! user's temp folder (an elevated process of the same account shares it) because an elevated child's console
//! cannot be read directly.

use serde::Serialize;

const CLI: &str = r"C:\Program Files\Dell\DellOptimizer\do-cli.exe";

/// The settings the panel shows and may change, with the values Dell accepts.
pub const SETTINGS: [(&str, &[&str]); 4] = [
    ("SystemPowerConfiguration.ThermalMode", &["Optimized", "Cool", "Quiet", "Ultra"]),
    ("SystemPowerConfiguration.SyncThermalModeAndWindowsPowerSlider", &["True", "False"]),
    ("DynamicCharge.State", &["True", "False"]),
    ("BatteryExtender.State", &["True", "False"]),
];

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct DellSettings {
    pub installed: bool,
    /// name -> value, for the names in `SETTINGS` that the CLI reported.
    pub values: std::collections::BTreeMap<String, String>,
}

pub fn installed() -> bool {
    std::path::Path::new(CLI).is_file()
}

/// Pure: the known settings' values out of `do-cli /get`'s text. It prints one block per setting (seen on Richard's
/// laptop, 2026-12-10): an index line, then indented « Name: … », « Value: … », « Description: … » … lines, then a
/// blank line. A name's value is the next « Value: » line in its block; only an accepted value counts.
pub fn parse(text: &str) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    let mut current: Option<(&str, &[&str])> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            current = None;
        } else if let Some(name) = line.strip_prefix("Name:") {
            current = SETTINGS.iter().find(|(n, _)| *n == name.trim()).map(|(n, v)| (*n, *v));
        } else if let (Some(value), Some((name, allowed))) = (line.strip_prefix("Value:"), current) {
            if let Some(v) = allowed.iter().find(|a| a.eq_ignore_ascii_case(value.trim())) {
                out.insert(name.to_string(), v.to_string());
            }
            current = None;
        }
    }
    out
}

/// Run do-cli elevated with `args`, wait for it (the UAC prompt included, two minutes at most) and return its output.
fn run_elevated(args: &str) -> Result<String, String> {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    if !installed() {
        return Err("Dell Optimizer is not installed".into());
    }
    let out = std::env::temp_dir().join(format!("lucent-dell-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let params = format!("/d /c \"\"{CLI}\" {args} > \"{}\" 2>&1\"", out.display());
    let verb = super::wide("runas");
    let file = super::wide("cmd.exe");
    let params_w = super::wide(&params);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: windows::core::PCWSTR(verb.as_ptr()),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpParameters: windows::core::PCWSTR(params_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        // Declined UAC prompt: ERROR_CANCELLED.
        ShellExecuteExW(&mut info).map_err(|e| if e.code().0 as u32 == 0x800704C7 { "Administrator permission was declined".to_string() } else { e.message() })?;
        if info.hProcess.is_invalid() {
            return Err("Dell Optimizer did not start".into());
        }
        let waited = WaitForSingleObject(info.hProcess, 120_000);
        let mut code = 0u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if waited != WAIT_OBJECT_0 {
            return Err("Dell Optimizer did not answer".into());
        }
        let text = std::fs::read(&out).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let _ = std::fs::remove_file(&out);
        if code != 0 && !text.contains("SuccessResult") {
            let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
            return Err(if last.is_empty() { format!("Dell Optimizer failed (code {code})") } else { last });
        }
        Ok(text)
    }
}

pub fn read() -> Result<DellSettings, String> {
    let text = run_elevated("/get")?;
    Ok(DellSettings { installed: true, values: parse(&text) })
}

/// Change one of `SETTINGS` (anything else is refused before any prompt).
pub fn set(name: &str, value: &str) -> Result<(), String> {
    let allowed = SETTINGS.iter().find(|(n, _)| *n == name).map(|(_, v)| *v).ok_or_else(|| format!("{name} cannot be changed here"))?;
    let value = allowed.iter().find(|v| v.eq_ignore_ascii_case(value)).ok_or_else(|| format!("{value} is not a value for {name}"))?;
    let text = run_elevated(&format!("/configure -name={name} -value={value}"))?;
    if text.contains("SuccessResult") { Ok(()) } else { Err(text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Dell Optimizer did not confirm").trim().to_string()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_name_and_value_blocks() {
        // do-cli /get, elevated, on Richard's laptop (2026-12-10), trimmed to three blocks.
        let text = "10:\n   Name: SystemPowerConfiguration.SyncThermalModeAndWindowsPowerSlider\n   Value: False\n   Description: Sync ThermalMode And Windows Power Slider\n   SupportedValues: [ True, False ]\n   IsReadOnly: False\n\n\
11:\n   Name: SystemPowerConfiguration.ThermalMode\n   Value: Ultra\n   Description: Thermal mode\n   SupportedValues: [ Optimized, Cool, Quiet, Ultra ]\n   IsReadOnly: False\n\n\
12:\n   Name: Something.Else\n   Value: True\n\n\
13:\n   Name: DynamicCharge.State\n   Value: true\n\nProgram exited with return code: 0\n";
        let v = parse(text);
        assert_eq!(v.get("SystemPowerConfiguration.ThermalMode").map(String::as_str), Some("Ultra"));
        assert_eq!(v.get("SystemPowerConfiguration.SyncThermalModeAndWindowsPowerSlider").map(String::as_str), Some("False"));
        assert_eq!(v.get("DynamicCharge.State").map(String::as_str), Some("True"));
        assert_eq!(v.get("BatteryExtender.State"), None);
        assert_eq!(v.len(), 3);
    }
}
