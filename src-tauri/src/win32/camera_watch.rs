//! Who has the camera (build 151). The consent store that `calls.rs` reads stopped being written on Richard's Dell on
//! 2026-10-21, for the webcam as for the microphone (checked 2026-12-14: he has used the camera in Zoom since, and
//! the newest entry is still from October). Media Foundation's sensor activity monitor is the source Windows' own
//! camera indicator uses: it calls back whenever a process starts or stops streaming from a camera. Event-driven,
//! nothing polls. Every change is one exit.log line, so it can be checked on the machine.

use parking_lot::Mutex;
use windows::Win32::Media::MediaFoundation::{
    IMFSensorActivitiesReport, IMFSensorActivitiesReportCallback, IMFSensorActivitiesReportCallback_Impl, MF_VERSION, MFCreateSensorActivityMonitor,
    MFSTARTUP_LITE, MFStartup,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::implement;

/// Apps streaming from a camera now, with since when (Unix ms).
static NOW: Mutex<Vec<(String, i64)>> = Mutex::new(Vec::new());

/// Pure: the new list from the apps streaming now, keeping the start time of those already there.
pub fn carry(before: &[(String, i64)], mut apps: Vec<String>, now_ms: i64) -> Vec<(String, i64)> {
    apps.sort();
    apps.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    apps.into_iter()
        .map(|app| {
            let since = before.iter().find(|(a, _)| a.eq_ignore_ascii_case(&app)).map_or(now_ms, |(_, t)| *t);
            (app, since)
        })
        .collect()
}

#[implement(IMFSensorActivitiesReportCallback)]
struct Callback;

impl IMFSensorActivitiesReportCallback_Impl for Callback_Impl {
    fn OnActivitiesReport(&self, report: windows::core::Ref<IMFSensorActivitiesReport>) -> windows::core::Result<()> {
        let Some(report) = report.as_ref() else { return Ok(()) };
        let own = std::process::id();
        let mut apps = Vec::new();
        unsafe {
            for i in 0..report.GetCount().unwrap_or(0) {
                let Ok(sensor) = report.GetActivityReport(i) else { continue };
                for p in 0..sensor.GetProcessCount().unwrap_or(0) {
                    let Ok(process) = sensor.GetProcessActivity(p) else { continue };
                    if !process.GetStreamingState().is_ok_and(|b| b.as_bool()) {
                        continue;
                    }
                    let pid = process.GetProcessId().unwrap_or(0);
                    if pid == 0 || pid == own {
                        continue;
                    }
                    if let Some(path) = super::apps_enum::process_image_path(pid) {
                        apps.push(super::calls::label(&path.replace('\\', "#"), false));
                    }
                }
            }
        }
        let mut now = NOW.lock();
        let next = carry(&now, apps, chrono::Utc::now().timestamp_millis());
        let names = |list: &[(String, i64)]| list.iter().map(|(a, _)| a.as_str()).collect::<Vec<_>>().join(", ");
        if names(&now) != names(&next) {
            super::exit_log(&format!("camera: {}", if next.is_empty() { "free".to_string() } else { format!("in use by {}", names(&next)) }));
        }
        *now = next;
        Ok(())
    }
}

/// Apps on a camera now.
pub fn holders() -> Vec<(String, i64)> {
    NOW.lock().clone()
}

/// Starts the monitor on its own thread, which then only keeps it alive.
pub fn start() {
    let _ = std::thread::Builder::new().name("lucent-camera".into()).spawn(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Err(err) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
            super::exit_log(&format!("camera watch: Media Foundation did not start ({err})"));
            return;
        }
        let callback: IMFSensorActivitiesReportCallback = Callback.into();
        let monitor = match MFCreateSensorActivityMonitor(&callback) {
            Ok(m) => m,
            Err(err) => {
                super::exit_log(&format!("camera watch: no activity monitor ({err})"));
                return;
            }
        };
        match monitor.Start() {
            Ok(()) => super::exit_log("camera watch: on"),
            Err(err) => super::exit_log(&format!("camera watch: did not start ({err})")),
        }
        loop {
            std::thread::park();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_keeps_its_start_time_while_it_streams() {
        let a = carry(&[], vec!["Zoom".into()], 1_000);
        assert_eq!(a, vec![("Zoom".to_string(), 1_000)]);
        let b = carry(&a, vec!["zoom".into(), "Camera".into(), "Zoom".into()], 5_000);
        assert_eq!(b, vec![("Camera".to_string(), 5_000), ("Zoom".to_string(), 1_000)]);
        assert!(carry(&b, vec![], 9_000).is_empty());
    }
}
