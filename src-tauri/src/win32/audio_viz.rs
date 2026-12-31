//! A live spectrum of what is playing, for the music tile, its flyout and the floating player (Richard, 2026-12-12:
//! « can we add some more audio related visualizatiosn to make it mroe lively »).
//!
//! WASAPI loopback on the default output device (what the speakers get; no microphone, nothing recorded or
//! stored: each 1024-sample window is turned into 16 band levels and dropped). It only runs while a page asked
//! for it (a heartbeat every few seconds from `audio_viz_subscribe`, per window, so a window that closes without
//! saying so stops counting after 12 s), the setting is on, and the shown media session is playing;
//! otherwise the capture is released. Levels go out as `audio:spectrum` at about 30 per second.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

pub const BANDS: usize = 16;
pub const N: usize = 1024;
const LOW_HZ: f32 = 45.0;
const HIGH_HZ: f32 = 14_000.0;
/// The quietest level shown (dB below full scale of one band's magnitude).
const FLOOR_DB: f32 = -62.0;
const FRAME: Duration = Duration::from_millis(33);
/// Between looks while everything is silent: well inside the 200 ms the loopback buffer holds.
const QUIET_FRAME: Duration = Duration::from_millis(100);
/// No packet for this long is silence, not the normal gap between two packets.
const SILENT_AFTER: Duration = Duration::from_millis(100);

// ---------------------------------------------------------------------------------------------
// Pure
// ---------------------------------------------------------------------------------------------

/// In-place radix-2 FFT (length a power of two).
pub fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let nr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = nr;
            }
        }
        len <<= 1;
    }
}

/// Pure: FFT bin ranges of the bands, log-spaced from LOW_HZ to HIGH_HZ (each at least one bin, none overlapping).
pub fn band_bins(rate: f32) -> Vec<(usize, usize)> {
    let bin_hz = rate / N as f32;
    let max_bin = N / 2 - 1;
    let high = HIGH_HZ.min(rate / 2.0 - bin_hz);
    let mut out = Vec::with_capacity(BANDS);
    let mut prev_end = 0usize;
    for b in 0..BANDS {
        let f0 = LOW_HZ * (high / LOW_HZ).powf(b as f32 / BANDS as f32);
        let f1 = LOW_HZ * (high / LOW_HZ).powf((b + 1) as f32 / BANDS as f32);
        let start = ((f0 / bin_hz).floor() as usize).max(prev_end).max(1).min(max_bin);
        let end = ((f1 / bin_hz).ceil() as usize).max(start + 1).min(max_bin + 1);
        out.push((start, end));
        prev_end = end;
    }
    out
}

/// Pure: band levels 0..1 from one window of mono samples (Hann window, peak magnitude per band, in dB).
pub fn bands(samples: &[f32], bins: &[(usize, usize)]) -> [f32; BANDS] {
    let mut re = [0f32; N];
    let mut im = [0f32; N];
    for (i, s) in samples.iter().take(N).enumerate() {
        let w = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (N - 1) as f32).cos();
        re[i] = s * w;
    }
    fft(&mut re, &mut im);
    let mut out = [0f32; BANDS];
    for (b, &(s, e)) in bins.iter().enumerate().take(BANDS) {
        let peak = (s..e).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt()).fold(0.0f32, f32::max);
        // A full-scale sine under a Hann window peaks at N/4.
        let db = 20.0 * (peak / (N as f32 / 4.0)).max(1e-9).log10();
        out[b] = ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0);
    }
    out
}

/// Pure: fast rise, slow fall, so the bars bounce rather than flicker.
pub fn smooth(prev: &mut [f32; BANDS], next: &[f32; BANDS]) {
    for (p, n) in prev.iter_mut().zip(next) {
        *p = if *n > *p { *p + (*n - *p) * 0.65 } else { (*p - 0.045).max(*n) };
    }
}

/// Pure: interleaved samples of any shared-mode format, mixed to mono f32. `kind`: 'f' float, 'i' integer.
pub fn to_mono(data: &[u8], channels: usize, bits: usize, kind: char, out: &mut Vec<f32>) {
    let bytes = bits / 8;
    if channels == 0 || bytes == 0 {
        return;
    }
    let frame = channels * bytes;
    for f in data.chunks_exact(frame) {
        let mut sum = 0.0f32;
        for c in f.chunks_exact(bytes) {
            sum += match (kind, bytes) {
                ('f', 4) => f32::from_le_bytes([c[0], c[1], c[2], c[3]]),
                ('f', 8) => f64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]) as f32,
                ('i', 2) => i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0,
                ('i', 3) => (i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8) as f32 / 8_388_608.0,
                ('i', 4) => i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_648.0,
                _ => 0.0,
            };
        }
        out.push(sum / channels as f32);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Spectrum {
    /// Band levels 0..255, low to high.
    pub b: Vec<u8>,
    /// Bass energy 0..255 (the lowest three bands), for pulses.
    pub bass: u8,
}

pub fn spectrum(levels: &[f32; BANDS]) -> Spectrum {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Spectrum { b: levels.iter().map(|v| q(*v)).collect(), bass: q((levels[0] + levels[1] + levels[2]) / 3.0) }
}

// ---------------------------------------------------------------------------------------------
// Capture
// ---------------------------------------------------------------------------------------------

/// Window label → its last heartbeat.
static SUBS: Lazy<Mutex<HashMap<String, Instant>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static RUNNING: AtomicBool = AtomicBool::new(false);
const STALE: Duration = Duration::from_secs(12);

fn any_subscriber() -> bool {
    let mut subs = SUBS.lock();
    subs.retain(|_, t| t.elapsed() < STALE);
    !subs.is_empty()
}

/// A window shows a visualizer (`on`, repeated every few seconds) or stopped showing one.
pub fn subscribe(app: &AppHandle, label: &str, on: bool) {
    if on {
        SUBS.lock().insert(label.to_string(), Instant::now());
        if !RUNNING.swap(true, Ordering::SeqCst) {
            let app = app.clone();
            if std::thread::Builder::new().name("lucent-audio-viz".into()).spawn(move || run(app)).is_err() {
                RUNNING.store(false, Ordering::SeqCst);
            }
        }
    } else {
        SUBS.lock().remove(label);
    }
}

fn wanted(app: &AppHandle) -> bool {
    app.state::<crate::AppState>().settings.read().music_visualizer && super::media_smtc::is_playing()
}

struct Capture {
    client: windows::Win32::Media::Audio::IAudioClient,
    capture: windows::Win32::Media::Audio::IAudioCaptureClient,
    device_id: String,
    channels: usize,
    bits: usize,
    kind: char,
    rate: f32,
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn default_device_id() -> Option<String> {
    use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
    unsafe {
        let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let d = e.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let id = d.GetId().ok()?;
        let s = id.to_string().ok();
        CoTaskMemFree(Some(id.0 as *const _));
        s
    }
}

fn open() -> Option<Capture> {
    use windows::Win32::Media::Audio::{
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
        WAVEFORMATEXTENSIBLE, eConsole, eRender,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
    const FLOAT: windows::core::GUID = windows::core::GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
    unsafe {
        let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = e.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let device_id = {
            let id = device.GetId().ok()?;
            let s = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.0 as *const _));
            s
        };
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
        let fmt = client.GetMixFormat().ok()?;
        let wf = *fmt;
        let (channels, bits, rate) = (wf.nChannels as usize, wf.wBitsPerSample as usize, wf.nSamplesPerSec as f32);
        let kind = match wf.wFormatTag {
            3 => 'f',
            1 => 'i',
            0xFFFE => {
                let ext = std::ptr::read_unaligned(fmt as *const WAVEFORMATEXTENSIBLE);
                let sub = ext.SubFormat;
                if sub == FLOAT { 'f' } else { 'i' }
            }
            _ => '?',
        };
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, fmt, None);
        CoTaskMemFree(Some(fmt as *const _));
        init.ok()?;
        if kind == '?' {
            return None;
        }
        let capture: IAudioCaptureClient = client.GetService().ok()?;
        client.Start().ok()?;
        Some(Capture { client, capture, device_id, channels, bits, kind, rate })
    }
}

/// Reads every packet waiting; the frames read, or `None` when the device went away (reopen).
fn drain(c: &Capture, ring: &mut Vec<f32>) -> Option<usize> {
    use windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_SILENT;
    let mut read = 0;
    unsafe {
        loop {
            let Ok(n) = c.capture.GetNextPacketSize() else { return None };
            if n == 0 {
                return Some(read);
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let (mut frames, mut flags) = (0u32, 0u32);
            if c.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None).is_err() {
                return None;
            }
            read += frames as usize;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                ring.extend(std::iter::repeat_n(0.0, frames as usize));
            } else {
                let len = frames as usize * c.channels * (c.bits / 8);
                to_mono(std::slice::from_raw_parts(data, len), c.channels, c.bits, c.kind, ring);
            }
            let _ = c.capture.ReleaseBuffer(frames);
            if ring.len() > N * 4 {
                ring.drain(..ring.len() - N * 2);
            }
        }
    }
}

fn run(app: AppHandle) {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    let inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let mut cap: Option<Capture> = None;
    let mut bins = Vec::new();
    let mut ring: Vec<f32> = Vec::with_capacity(N * 4);
    let mut level = [0f32; BANDS];
    let mut quiet_sent = false;
    let mut heard = Instant::now();
    let mut checked = Instant::now();
    let mut failed_at: Option<Instant> = None;
    while any_subscriber() {
        let start = Instant::now();
        if !wanted(&app) {
            cap = None; // release the device while nothing plays
            ring.clear();
            if !quiet_sent || level.iter().any(|v| *v > 0.0) {
                smooth(&mut level, &[0.0; BANDS]);
                let _ = app.emit("audio:spectrum", spectrum(&level));
                quiet_sent = level.iter().all(|v| *v == 0.0);
                std::thread::sleep(FRAME);
            } else {
                std::thread::sleep(Duration::from_millis(300));
            }
            continue;
        }
        // The default output changed (headphones plugged in): follow it.
        if cap.is_some() && checked.elapsed() > Duration::from_secs(2) {
            checked = Instant::now();
            if default_device_id().is_some_and(|id| cap.as_ref().is_some_and(|c| c.device_id != id)) {
                cap = None;
            }
        }
        if cap.is_none() && failed_at.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            cap = open();
            failed_at = cap.is_none().then(Instant::now);
            if let Some(c) = &cap {
                bins = band_bins(c.rate);
            }
            ring.clear();
        }
        if let Some(c) = &cap {
            match drain(c, &mut ring) {
                None => cap = None,
                Some(0) => {}
                Some(_) => heard = Instant::now(),
            }
        }
        // Loopback delivers nothing while nothing renders here (playback sent elsewhere, a stalled stream): without
        // this the last window was analysed again and again and the bars stood still.
        if heard.elapsed() > SILENT_AFTER {
            ring.clear();
        }
        let next = if ring.len() >= N && !bins.is_empty() { bands(&ring[ring.len() - N..], &bins) } else { [0.0; BANDS] };
        smooth(&mut level, &next);
        // Silence is sent once, then looked at more slowly until something sounds.
        let quiet = level.iter().all(|v| *v == 0.0);
        if !(quiet && quiet_sent) {
            let _ = app.emit("audio:spectrum", spectrum(&level));
        }
        quiet_sent = quiet;
        std::thread::sleep(if quiet { QUIET_FRAME } else { FRAME }.saturating_sub(start.elapsed()));
    }
    drop(cap);
    let _ = app.emit("audio:spectrum", spectrum(&[0.0; BANDS]));
    if inited {
        unsafe { CoUninitialize() };
    }
    RUNNING.store(false, Ordering::SeqCst);
    // A subscriber that came in while this thread was finishing would otherwise wait for nothing.
    if any_subscriber() && !RUNNING.swap(true, Ordering::SeqCst) {
        let _ = std::thread::Builder::new().name("lucent-audio-viz".into()).spawn(move || run(app));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f32, rate: f32, amp: f32) -> Vec<f32> {
        (0..N).map(|i| amp * (2.0 * std::f32::consts::PI * hz * i as f32 / rate).sin()).collect()
    }

    #[test]
    fn a_tone_lights_its_own_band_and_silence_none() {
        let rate = 48_000.0;
        let bins = band_bins(rate);
        assert_eq!(bins.len(), BANDS);
        assert!(bins.windows(2).all(|w| w[0].1 <= w[1].0), "bands do not overlap");
        let low = bands(&sine(80.0, rate, 0.8), &bins);
        let high = bands(&sine(6_000.0, rate, 0.8), &bins);
        let top = |b: &[f32; BANDS]| b.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(i, _)| i).unwrap();
        assert!(top(&low) <= 2, "80 Hz is a bass band: {low:?}");
        assert!(top(&high) >= 10, "6 kHz is a high band: {high:?}");
        assert!(low[top(&low)] > 0.9);
        assert_eq!(bands(&[0.0; N], &bins), [0.0; BANDS]);
        let quiet = bands(&sine(80.0, rate, 0.01), &bins);
        assert!(quiet[top(&quiet)] < low[top(&low)], "louder is taller");
    }

    #[test]
    fn bars_rise_fast_and_fall_slowly() {
        let mut v = [0f32; BANDS];
        smooth(&mut v, &[1.0; BANDS]);
        assert!(v[0] > 0.6);
        let up = v[0];
        smooth(&mut v, &[0.0; BANDS]);
        assert!(v[0] < up && v[0] > up - 0.05);
    }

    #[test]
    fn samples_of_each_format_mix_to_mono() {
        let mut out = Vec::new();
        let f: Vec<u8> = [0.5f32, -0.5, 1.0, 0.0].iter().flat_map(|x| x.to_le_bytes()).collect();
        to_mono(&f, 2, 32, 'f', &mut out);
        assert_eq!(out, vec![0.0, 0.5]);
        out.clear();
        let i: Vec<u8> = [16384i16, 16384].iter().flat_map(|x| x.to_le_bytes()).collect();
        to_mono(&i, 2, 16, 'i', &mut out);
        assert_eq!(out, vec![0.5]);
        out.clear();
        to_mono(&[0x00, 0x00, 0xC0], 1, 24, 'i', &mut out); // -0.5 in 24-bit
        assert_eq!(out, vec![-0.5]);
        assert_eq!(spectrum(&[1.0; BANDS]).bass, 255);
    }
}
