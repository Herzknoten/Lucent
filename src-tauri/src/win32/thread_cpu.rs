//! Which of Herzbar's own threads use the CPU (build 99; 94 idled at 3.6 % of a core in lucent.exe itself, and
//! guessing which loop is not measuring). `lucent://diag/threads` samples every thread of this process twice,
//! 10 s apart, and writes `%APPDATA%\lucent\threads.txt`: busiest first, with each thread's name (Rust threads are
//! named, e.g. `lucent-hittest`; WebView2 and system threads show as « unnamed »).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HLOCAL, LocalFree};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next};
use windows::Win32::System::Threading::{GetThreadDescription, GetThreadTimes, OpenThread, THREAD_QUERY_LIMITED_INFORMATION};

const SAMPLE: Duration = Duration::from_secs(10);

/// IPC commands seen during a sample (the async pool's work, by name); off and free outside one.
static COUNTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static IPC: parking_lot::Mutex<Option<HashMap<String, u32>>> = parking_lot::Mutex::new(None);

/// Called for every invoke (lib.rs); counts only while a report samples.
pub fn count_ipc(command: &str) {
    if COUNTING.load(std::sync::atomic::Ordering::Relaxed) {
        if let Some(map) = IPC.lock().as_mut() {
            *map.entry(command.to_string()).or_default() += 1;
        }
    }
}

fn ticks(f: FILETIME) -> u64 {
    (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)
}

/// tid → (name, kernel + user time in 100 ns units).
fn sample() -> HashMap<u32, (String, u64)> {
    let mut out = HashMap::new();
    let pid = std::process::id();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else { return out };
        let mut e = THREADENTRY32 { dwSize: std::mem::size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut ok = Thread32First(snap, &mut e).is_ok();
        while ok {
            if e.th32OwnerProcessID == pid {
                if let Ok(h) = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, e.th32ThreadID) {
                    let (mut c, mut x, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
                    if GetThreadTimes(h, &mut c, &mut x, &mut k, &mut u).is_ok() {
                        let name = match GetThreadDescription(h) {
                            Ok(p) if !p.is_null() => {
                                let s = p.to_string().unwrap_or_default();
                                let _ = LocalFree(Some(HLOCAL(p.0 as *mut _)));
                                s
                            }
                            _ => String::new(),
                        };
                        out.insert(e.th32ThreadID, (if name.is_empty() { "unnamed".into() } else { name }, ticks(k) + ticks(u)));
                    }
                    let _ = CloseHandle(h);
                }
            }
            ok = Thread32Next(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// Rows (name, tid, % of one core over the window), busiest first; threads that appeared midway count from 0.
pub fn rank(a: &HashMap<u32, (String, u64)>, b: &HashMap<u32, (String, u64)>, window: Duration) -> Vec<(String, u32, f64)> {
    let span = window.as_nanos() as f64 / 100.0;
    let mut rows: Vec<_> = b
        .iter()
        .map(|(tid, (name, t))| {
            let before = a.get(tid).map(|(_, t0)| *t0).unwrap_or(0);
            (name.clone(), *tid, (t.saturating_sub(before)) as f64 / span * 100.0)
        })
        .collect();
    rows.sort_by(|x, y| y.2.total_cmp(&x.2));
    rows
}

/// Samples, then writes the report; returns its path.
pub fn report() -> Result<String, String> {
    *IPC.lock() = Some(HashMap::new());
    COUNTING.store(true, std::sync::atomic::Ordering::Relaxed);
    let a = sample();
    let t0 = Instant::now();
    std::thread::sleep(SAMPLE);
    let b = sample();
    COUNTING.store(false, std::sync::atomic::Ordering::Relaxed);
    let ipc = IPC.lock().take().unwrap_or_default();
    let rows = rank(&a, &b, t0.elapsed());
    let total: f64 = rows.iter().map(|r| r.2).sum();
    let mut text = format!(
        "Herzbar {} thread CPU, {} s from {} ({} threads, total {:.2} % of one core)\n\n",
        env!("CARGO_PKG_VERSION"),
        SAMPLE.as_secs(),
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        rows.len(),
        total
    );
    // Same-named threads (tokio workers, WebView2 pools) also summed, so a pool that is busy in total shows.
    let mut by_name: HashMap<&str, (f64, usize)> = HashMap::new();
    for (name, _, pct) in &rows {
        let e = by_name.entry(name.as_str()).or_default();
        e.0 += pct;
        e.1 += 1;
    }
    let mut named: Vec<_> = by_name.into_iter().collect();
    named.sort_by(|x, y| y.1.0.total_cmp(&x.1.0));
    text.push_str("By name:\n");
    for (name, (pct, n)) in named.iter().take(25) {
        text.push_str(&format!("  {pct:6.2} %  {name} (x{n})\n"));
    }
    text.push_str("\nBusiest threads:\n");
    for (name, tid, pct) in rows.iter().take(25) {
        text.push_str(&format!("  {pct:6.2} %  {name}  tid {tid}\n"));
    }
    let mut calls: Vec<_> = ipc.into_iter().collect();
    calls.sort_by(|x, y| y.1.cmp(&x.1).then_with(|| x.0.cmp(&y.0)));
    text.push_str(&format!("\nIPC calls in the window ({} in all):\n", calls.iter().map(|c| c.1).sum::<u32>()));
    for (name, n) in calls.iter().take(30) {
        text.push_str(&format!("  {n:5}  {name}\n"));
    }
    let dir = std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("lucent")).ok_or("no APPDATA")?;
    let path = dir.join("threads.txt");
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::rank;
    use std::collections::HashMap;
    use std::time::Duration;

    #[test]
    fn ranks_by_cpu_over_the_window() {
        let a: HashMap<u32, (String, u64)> = [(1, ("a".to_string(), 100)), (2, ("b".to_string(), 0))].into();
        // 10 s window = 100_000_000 units; thread 2 used 5_000_000 (5 %), thread 3 is new with 1_000_000 (1 %).
        let b: HashMap<u32, (String, u64)> = [(1, ("a".to_string(), 100)), (2, ("b".to_string(), 5_000_000)), (3, ("c".to_string(), 1_000_000))].into();
        let r = rank(&a, &b, Duration::from_secs(10));
        assert_eq!(r[0].1, 2);
        assert!((r[0].2 - 5.0).abs() < 1e-9);
        assert_eq!(r[1].1, 3);
        assert!((r[2].2).abs() < 1e-9);
    }
}
