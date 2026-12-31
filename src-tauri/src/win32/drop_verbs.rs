//! Drop verbs (Richard, 2026-12-09): files dragged onto the full bar's middle offer a few verbs. The page handles
//! the Shelf and the Todoist task; this file does the rest: copy the paths as text, copy the files into a folder
//! (Settings: « Send-to folder », e.g. a network share), and send them to a device with Taildrop (Settings:
//! « Taildrop device », runs `tailscale file cp`).

use std::path::{Path, PathBuf};

/// The paths as text, one per line, quoted when they hold a space (ready for a terminal or a chat).
pub fn paths_text(paths: &[String]) -> String {
    paths.iter().map(|p| if p.contains(' ') { format!("\"{p}\"") } else { p.clone() }).collect::<Vec<_>>().join("\r\n")
}

/// The Taildrop setting: device names, comma- or space-separated, each one valid (« iphone, rec-dev »).
pub fn devices(setting: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in setting.split([',', ' ', ';']).map(str::trim).filter(|d| valid_device(d)) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(d)) {
            out.push(d.to_string());
        }
    }
    out
}

/// A Tailscale device name: letters, digits, dashes and dots only (it goes on a command line).
pub fn valid_device(name: &str) -> bool {
    !name.is_empty() && name.len() <= 63 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') && !name.starts_with(['-', '.'])
}

/// `dir/name`, or `dir/stem (2).ext`, `(3)`, … when taken: never overwrites.
pub fn free_name(dir: &Path, name: &str, taken: impl Fn(&Path) -> bool) -> PathBuf {
    let first = dir.join(name);
    if !taken(&first) {
        return first;
    }
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = p.extension().and_then(|s| s.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
    (2..1000).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|c| !taken(c)).unwrap_or(first)
}

/// Copy files (not folders) into `folder`; returns how many were copied, or the first error.
pub fn send_to_folder(paths: &[String], folder: &str) -> Result<usize, String> {
    let dir = Path::new(folder.trim());
    if folder.trim().is_empty() {
        return Err("Set a send-to folder in Settings first".into());
    }
    if !dir.is_dir() {
        return Err(format!("{} is not reachable", dir.display()));
    }
    let mut copied = 0;
    for p in paths {
        let src = Path::new(p);
        if !src.is_file() {
            continue; // folders are skipped: a recursive copy onto a share is not a one-click thing
        }
        let Some(name) = src.file_name().and_then(|n| n.to_str()) else { continue };
        let dest = free_name(dir, name, |c| c.exists());
        std::fs::copy(src, &dest).map_err(|e| format!("{name}: {e}"))?;
        copied += 1;
    }
    if copied == 0 { Err("Only files can be sent (folders are skipped)".into()) } else { Ok(copied) }
}

/// `tailscale file cp <files…> <device>:` (Tailscale's own CLI, no window).
#[cfg(windows)]
pub fn taildrop(paths: &[String], device: &str) -> Result<usize, String> {
    use std::os::windows::process::CommandExt;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;
    let device = device.trim();
    if !valid_device(device) {
        return Err("Set a Taildrop device name in Settings first".into());
    }
    let files: Vec<&String> = paths.iter().filter(|p| Path::new(p).is_file()).collect();
    if files.is_empty() {
        return Err("Only files can be sent (folders are skipped)".into());
    }
    let exe = std::env::var("ProgramFiles").map(|d| PathBuf::from(d).join("Tailscale").join("tailscale.exe")).ok().filter(|p| p.is_file()).unwrap_or_else(|| PathBuf::from("tailscale.exe"));
    let out = std::process::Command::new(exe)
        .arg("file")
        .arg("cp")
        .args(files.iter().map(|s| s.as_str()))
        .arg(format!("{device}:"))
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .map_err(|e| format!("Tailscale is not installed or not running ({e})"))?;
    if out.status.success() {
        Ok(files.len())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().next().unwrap_or("Taildrop failed").chars().take(200).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_with_spaces_are_quoted_one_per_line() {
        let t = paths_text(&["C:\\a.txt".into(), "C:\\My Docs\\b.pdf".into()]);
        assert_eq!(t, "C:\\a.txt\r\n\"C:\\My Docs\\b.pdf\"");
    }

    #[test]
    fn several_taildrop_devices_can_be_set() {
        assert_eq!(devices("iphone, rec-dev"), ["iphone", "rec-dev"]);
        assert_eq!(devices(" rec-dev ;REC-DEV,,x&calc"), ["rec-dev"]);
        assert!(devices("").is_empty());
    }

    #[test]
    fn device_names_are_plain() {
        assert!(valid_device("iphone-15"));
        assert!(valid_device("pixel.tail"));
        assert!(!valid_device(""));
        assert!(!valid_device("-x"));
        assert!(!valid_device("a b"));
        assert!(!valid_device("a;calc"));
    }

    #[test]
    fn a_taken_name_gets_a_number_and_nothing_is_overwritten() {
        let dir = Path::new("D");
        let taken = |p: &Path| p == dir.join("r.pdf") || p == dir.join("r (2).pdf");
        assert_eq!(free_name(dir, "r.pdf", taken), dir.join("r (3).pdf"));
        assert_eq!(free_name(dir, "new.txt", taken), dir.join("new.txt"));
        assert_eq!(free_name(dir, "Makefile", |p| p == dir.join("Makefile")), dir.join("Makefile (2)"));
    }
}
