//! Dell Optimizer's settings for the control center's Power page (Richard, 2026-12-10: « the sixth slot … change both
//! Windows power settings and also the Dell Optimizer settings »). Dell's CLI (`do-cli.exe`) needs administrator
//! rights even to read, so every read or change is one elevated run (one UAC prompt, ShellExecute « runas »): no
//! elevated helper stays behind, nothing is scheduled, nothing is polled. Its output goes through a file in this
//! user's temp folder (an elevated process of the same account shares it) because an elevated child's console
//! cannot be read directly.

use serde::Serialize;

const CLI: &str = r"C:\Program Files\Dell\DellOptimizer\do-cli.exe";

/// The settings the panel shows and may change, with the values Dell accepts.
pub const SETTINGS: [(&str, &[&str]); 10] = [
    ("SystemPowerConfiguration.ThermalMode", &["Optimized", "Cool", "Quiet", "Ultra"]),
    ("SystemPowerConfiguration.SyncThermalModeAndWindowsPowerSlider", &["True", "False"]),
    ("DynamicCharge.State", &["True", "False"]),
    ("BatteryExtender.State", &["True", "False"]),
    // What the XPS 16 offers besides the first two (Dell Optimizer 6.3.7, read 2026-12-20; Richard: « show all the
    // settings changeable on this xps, and remove all other ones »). The list stays explicit: the elevated helper
    // runs nothing that is not named here.
    ("DellOptimizerConfiguration.Suggestions", &["True", "False"]),
    ("DellOptimizerConfiguration.StickyBanners", &["True", "False"]),
    ("Toast.GlobalNotification", &["True", "False"]),
    ("Privacy.CameraPrivacyNotifications", &["True", "False"]),
    ("Privacy.MicPrivacyNotifications", &["True", "False"]),
    ("Privacy.SafeScreenPrivacyNotifications", &["True", "False"]),
];

/// Said when the installed helper predates a setting; the page offers to update it on this text.
pub const STALE_HELPER: &str = "The helper is from an older Herzbar and does not know this setting. Update it (one administrator prompt)";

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
    if !installed() {
        return Err("Dell Optimizer is not installed".into());
    }
    let out = std::env::temp_dir().join(format!("lucent-dell-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let code = elevate("cmd.exe", &format!("/d /c \"\"{CLI}\" {args} > \"{}\" 2>&1\"", out.display()))?;
    let text = std::fs::read(&out).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let _ = std::fs::remove_file(&out);
    if code != 0 && !text.contains("SuccessResult") {
        let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        return Err(if last.is_empty() { format!("Dell Optimizer failed (code {code})") } else { last });
    }
    Ok(text)
}

/// ShellExecute « runas » of `file` `params`, hidden; waits (UAC prompt included, two minutes at most). Exit code.
fn elevate(file: &str, params: &str) -> Result<u32, String> {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let verb = super::wide("runas");
    let file = super::wide(file);
    let params_w = super::wide(params);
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
        Ok(code)
    }
}

pub fn read() -> Result<DellSettings, String> {
    let text = if helper_enabled() { via_helper(&Request { id: 0, op: "get".into(), name: String::new(), value: String::new() })? } else { run_elevated("/get")? };
    Ok(DellSettings { installed: true, values: parse(&text) })
}

/// Change one of `SETTINGS` (anything else is refused before any prompt).
pub fn set(name: &str, value: &str) -> Result<(), String> {
    let allowed = SETTINGS.iter().find(|(n, _)| *n == name).map(|(_, v)| *v).ok_or_else(|| format!("{name} cannot be changed here"))?;
    let value = allowed.iter().find(|v| v.eq_ignore_ascii_case(value)).ok_or_else(|| format!("{value} is not a value for {name}"))?;
    let text = if helper_enabled() {
        // The helper is a copy of the Herzbar that set it up: an older one refuses names it does not know.
        via_helper(&Request { id: 0, op: "set".into(), name: name.to_string(), value: value.to_string() }).map_err(|e| if e == "setting not allowed" { STALE_HELPER.to_string() } else { e })?
    } else {
        run_elevated(&format!("/configure -name={name} -value={value}"))?
    };
    if !text.contains("SuccessResult") {
        return Err(text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Dell Optimizer did not confirm").trim().to_string());
    }
    // do-cli says « SuccessResult » even for a setting this PC does not have (the XPS 16 has no Dynamic Charge, and
    // turning it on showed nothing, 2026-12-20): with the helper, where a read costs no prompt, the change is read
    // back. Without it a second administrator prompt would be the price, so the answer is taken as given.
    if helper_enabled() {
        let get = Request { id: 0, op: "get".into(), name: String::new(), value: String::new() };
        let mut verdict = took(&parse(&via_helper(&get)?), name, value);
        if matches!(&verdict, Err(why) if !why.starts_with("Not offered")) {
            // Dell can take a moment to report the new value.
            std::thread::sleep(std::time::Duration::from_millis(1500));
            verdict = took(&parse(&via_helper(&get)?), name, value);
        }
        verdict?;
    }
    Ok(())
}

/// Pure: did a change show up in what Dell reports afterwards?
pub fn took(values: &std::collections::BTreeMap<String, String>, name: &str, value: &str) -> Result<(), String> {
    match values.get(name) {
        None => Err("Not offered by Dell on this PC: Dell Optimizer does not list this setting".into()),
        Some(now) if now.eq_ignore_ascii_case(value) => Ok(()),
        Some(now) => Err(format!("Dell Optimizer still reports {now}: the change did not take")),
    }
}

// ---------------------------------------------------------------- the optional helper task (no prompt per change)
//
// Richard, 2026-12-10 (« yes »): one switch on the Power page registers a scheduled task that runs with highest
// privileges, on demand only (no trigger), and does exactly one validated do-cli call per run. Turning it on copies
// lucent.exe into Program Files first: Lucent installs per user, in a folder this account can write, and a task
// running that copy elevated would hand any program running as Richard administrator rights by swapping the exe.
// The request and result files are in this user's %LOCALAPPDATA%\lucent; the task trusts nothing in the request
// beyond the four whitelisted names and their values.

pub const HELPER_FLAG: &str = "--lucent-dell-helper";
const TASK: &str = "Lucent Dell helper";

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct Request {
    pub id: u64,
    /// "get" | "set"
    pub op: String,
    pub name: String,
    pub value: String,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct Reply {
    pub id: u64,
    pub ok: bool,
    pub text: String,
}

/// Pure: the one do-cli argument list a request may run, or why not.
pub fn helper_args(req: &Request) -> Result<Vec<String>, String> {
    match req.op.as_str() {
        "get" => Ok(vec!["/get".into()]),
        "set" => {
            let allowed = SETTINGS.iter().find(|(n, _)| *n == req.name).map(|(_, v)| *v).ok_or("setting not allowed")?;
            let value = allowed.iter().find(|v| **v == req.value).ok_or("value not allowed")?;
            Ok(vec!["/configure".into(), format!("-name={}", req.name), format!("-value={value}")])
        }
        _ => Err("unknown request".into()),
    }
}

fn data_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|p| std::path::PathBuf::from(p).join("lucent"))
    // Kept under the former name (build 143): the installed helper task is a copy of an older exe that reads and
    // writes this folder, and replacing a per-machine task needs an administrator prompt.
}

fn helper_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into())).join("Lucent Dell Helper")
}

fn hidden(program: &str, args: &[&str]) -> std::io::Result<std::process::Output> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(program).args(args).creation_flags(0x0800_0000).output()
}

pub fn helper_enabled() -> bool {
    hidden("schtasks.exe", &["/Query", "/TN", TASK]).map(|o| o.status.success()).unwrap_or(false)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Register the task (one UAC prompt): copy this exe into Program Files, then create the task from XML (no trigger,
/// highest privileges, this user, one minute at most, runs on battery).
pub fn enable_helper() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = helper_dir();
    let target = dir.join("lucent-dell-helper.exe");
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").map_err(|e| e.to_string())?);
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Lucent: applies one Dell Optimizer setting Lucent asked for (only the ones on its Power page). Runs only on demand.</Description></RegistrationInfo>
  <Triggers />
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>Queue</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <ExecutionTimeLimit>PT1M</ExecutionTimeLimit>
    <Hidden>true</Hidden>
  </Settings>
  <Actions Context="Author"><Exec><Command>{target}</Command><Arguments>{flag}</Arguments></Exec></Actions>
</Task>"#,
        user = xml_escape(&user),
        target = xml_escape(&target.display().to_string()),
        flag = HELPER_FLAG,
    );
    let tmp = std::env::temp_dir();
    let xml_path = tmp.join(format!("lucent-dell-task-{}.xml", std::process::id()));
    // schtasks reads task XML as UTF-16 (with its byte-order mark).
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    std::fs::write(&xml_path, bytes).map_err(|e| e.to_string())?;
    let script = format!(
        "/d /c \"(if not exist \"{dir}\" mkdir \"{dir}\") && copy /y \"{exe}\" \"{target}\" >nul && schtasks /Create /F /TN \"{TASK}\" /XML \"{xml}\" >nul\"",
        dir = dir.display(),
        exe = exe.display(),
        target = target.display(),
        xml = xml_path.display(),
    );
    let code = elevate("cmd.exe", &script);
    let _ = std::fs::remove_file(&xml_path);
    match code? {
        0 => Ok(()),
        c => Err(format!("Could not set up the helper (code {c})")),
    }
}

/// Remove the task and its copy of the exe (one UAC prompt).
pub fn disable_helper() -> Result<(), String> {
    let script = format!("/d /c \"schtasks /Delete /F /TN \"{TASK}\" >nul & rmdir /s /q \"{}\"\"", helper_dir().display());
    elevate("cmd.exe", &script)?;
    if helper_enabled() { Err("The helper task is still there".into()) } else { Ok(()) }
}

/// Lucent's side: hand `req` to the task and wait for its reply (30 s at most).
fn via_helper(req: &Request) -> Result<String, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let dir = data_dir().ok_or("no LOCALAPPDATA")?;
    let _ = std::fs::create_dir_all(&dir);
    let id = (std::process::id() as u64) << 32 | NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let req = Request { id, ..req.clone() };
    let result = dir.join("dell-result.json");
    let _ = std::fs::remove_file(&result);
    std::fs::write(dir.join("dell-request.json"), serde_json::to_vec(&req).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let run = hidden("schtasks.exe", &["/Run", "/TN", TASK]).map_err(|e| e.to_string())?;
    if !run.status.success() {
        return Err("The Dell helper task did not start".into());
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(150));
        let Ok(bytes) = std::fs::read(&result) else { continue };
        let Ok(reply) = serde_json::from_slice::<Reply>(&bytes) else { continue };
        if reply.id != id {
            continue;
        }
        let _ = std::fs::remove_file(&result);
        return if reply.ok { Ok(reply.text) } else { Err(reply.text) };
    }
    Err("The Dell helper did not answer".into())
}

/// The task's side (`lucent-dell-helper.exe --lucent-dell-helper`, elevated): one validated do-cli call, then exit.
pub fn run_helper() {
    let Some(dir) = data_dir() else { return };
    let Ok(bytes) = std::fs::read(dir.join("dell-request.json")) else { return };
    let _ = std::fs::remove_file(dir.join("dell-request.json"));
    let Ok(req) = serde_json::from_slice::<Request>(&bytes) else { return };
    let reply = match helper_args(&req) {
        Err(e) => Reply { id: req.id, ok: false, text: e },
        Ok(args) => {
            use std::os::windows::process::CommandExt;
            match std::process::Command::new(CLI).args(&args).creation_flags(0x0800_0000).output() {
                Err(e) => Reply { id: req.id, ok: false, text: e.to_string() },
                Ok(out) => {
                    let text = String::from_utf8_lossy(&out.stdout).into_owned();
                    let ok = out.status.success() || text.contains("SuccessResult");
                    let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Dell Optimizer failed").trim().to_string();
                    Reply { id: req.id, ok, text: if ok { text } else { last } }
                }
            }
        }
    };
    let tmp = dir.join("dell-result.json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec(&reply).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join("dell-result.json"));
    }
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

    #[test]
    fn the_helper_runs_only_whitelisted_calls() {
        let req = |op: &str, name: &str, value: &str| Request { id: 1, op: op.into(), name: name.into(), value: value.into() };
        assert_eq!(helper_args(&req("get", "", "")).unwrap(), vec!["/get"]);
        assert_eq!(
            helper_args(&req("set", "SystemPowerConfiguration.ThermalMode", "Cool")).unwrap(),
            vec!["/configure", "-name=SystemPowerConfiguration.ThermalMode", "-value=Cool"]
        );
        assert!(helper_args(&req("set", "SystemPowerConfiguration.ThermalMode", "Cool /reset")).is_err());
        assert!(helper_args(&req("set", "Other.Setting", "True")).is_err());
        assert_eq!(helper_args(&req("set", "Toast.GlobalNotification", "False")).unwrap(), vec!["/configure", "-name=Toast.GlobalNotification", "-value=False"]);
        assert!(helper_args(&req("set", "Privacy.SafeScreenPresence", "Present")).is_err());
        assert!(helper_args(&req("run", "", "")).is_err());
    }

    #[test]
    fn a_change_counts_only_when_dell_reports_it_afterwards() {
        // The XPS 16 (2026-12-20): thermal mode and the sync are reported, Dynamic Charge is not.
        let v = parse("1:\n   Name: SystemPowerConfiguration.ThermalMode\n   Value: Quiet\n\n");
        assert!(took(&v, "SystemPowerConfiguration.ThermalMode", "quiet").is_ok());
        assert!(took(&v, "SystemPowerConfiguration.ThermalMode", "Cool").unwrap_err().contains("still reports Quiet"));
        assert!(took(&v, "DynamicCharge.State", "True").unwrap_err().starts_with("Not offered"));
    }
}
