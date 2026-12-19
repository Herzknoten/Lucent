//! Which Office documents are open right now, as local paths (Richard, 2026-12-10: decks opened from « OneDrive -
//! PennO365 » are open by their SharePoint URL and leave no « ~$ » lock file beside the local copy).
//!
//! PowerPoint, Excel and Word are asked through the Running Object Table (GetActiveObject: never starts them) for
//! the FullName of each open presentation, workbook and document; nothing else is read and every reference is
//! released before the call returns, so Herzbar never keeps an Office app alive. https FullNames become local paths
//! through the OneDrive sync engine's mounts (HKCU\Software\SyncEngines\Providers\OneDrive\<key>: UrlNamespace,
//! MountPoint).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Pure: « %20 » and friends decoded (invalid escapes are kept as they are).
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            let hex = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
            out.push(hex(b[i + 1]) * 16 + hex(b[i + 2]));
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Pure: a URL-ish string compared case-insensitively, decoded, with one trailing « / ».
fn norm_ns(ns: &str) -> String {
    let mut n = percent_decode(ns.trim()).to_lowercase();
    if !n.ends_with('/') {
        n.push('/');
    }
    n
}

/// Pure: an Office FullName as a local path. Local paths come back as they are; an https one is mapped through the
/// OneDrive mount with the longest matching UrlNamespace. None when no mount covers it.
pub fn map_full_name(full: &str, mounts: &[(String, PathBuf)]) -> Option<PathBuf> {
    let full = full.trim();
    let lower = full.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return (!full.is_empty()).then(|| PathBuf::from(full));
    }
    // Drop any query or fragment (« ?web=1 »), then decode.
    let cut = full.find(['?', '#']).unwrap_or(full.len());
    let decoded = percent_decode(&full[..cut]);
    let dl = decoded.to_lowercase();
    let (ns, mount) = mounts
        .iter()
        .map(|(ns, m)| (norm_ns(ns), m))
        .filter(|(ns, _)| dl.starts_with(ns.as_str()))
        .max_by_key(|(ns, _)| ns.len())?;
    // Same character count after lowercasing is not guaranteed for every script: cut by chars, not bytes.
    let rest: String = decoded.chars().skip(ns.chars().count()).collect();
    let mut p = mount.clone();
    for part in rest.split('/').filter(|p| !p.is_empty()) {
        if part == "." || part == ".." {
            return None;
        }
        p.push(part);
    }
    Some(p)
}

/// Pure: a path inside a folder root, as its relative path with « / » separators (Syncthing's « sub »). Compared
/// case-insensitively on whole components, as Windows does.
pub fn relative_to(root: &Path, path: &Path) -> Option<String> {
    let r: Vec<String> = root.to_string_lossy().split(['\\', '/']).filter(|s| !s.is_empty()).map(|s| s.to_lowercase()).collect();
    let p: Vec<String> = path.to_string_lossy().split(['\\', '/']).filter(|s| !s.is_empty()).map(String::from).collect();
    if r.is_empty() || p.len() <= r.len() || p.iter().zip(&r).any(|(a, b)| a.to_lowercase() != *b) {
        return None;
    }
    Some(p[r.len()..].join("/"))
}

// ---------------------------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------------------------

const APPS: [(&str, &str, &str); 3] =
    [("POWERPNT.EXE", "PowerPoint.Application", "Presentations"), ("EXCEL.EXE", "Excel.Application", "Workbooks"), ("WINWORD.EXE", "Word.Application", "Documents")];

/// Whether PowerPoint, Excel or Word is running (a cheap process snapshot; COM is only asked when one is).
pub fn office_running() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    let mut found = false;
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return true }; // unknown: ask COM
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok && !found {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            found = APPS.iter().any(|(exe, _, _)| name.eq_ignore_ascii_case(exe));
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    found
}

/// The OneDrive sync engine's mounts: (UrlNamespace, MountPoint), one per synced library.
pub fn onedrive_mounts() -> Vec<(String, PathBuf)> {
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW};
    use windows::core::{PCWSTR, PWSTR};
    let mut out = Vec::new();
    let base = super::wide("Software\\SyncEngines\\Providers\\OneDrive");
    let mut key = HKEY::default();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(base.as_ptr()), None, KEY_READ, &mut key).is_err() {
            return out;
        }
        let get = |sub: &[u16], name: &str| -> Option<String> {
            let wname = super::wide(name);
            let mut buf = vec![0u16; 2048];
            let mut size = (buf.len() * 2) as u32;
            RegGetValueW(key, PCWSTR(sub.as_ptr()), PCWSTR(wname.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)).ok().ok()?;
            Some(super::from_wide(&buf[..(size as usize / 2)]))
        };
        for i in 0..512u32 {
            let mut name = [0u16; 512];
            let mut len = name.len() as u32;
            let r = RegEnumKeyExW(key, i, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None);
            if r == windows::Win32::Foundation::ERROR_NO_MORE_ITEMS {
                break;
            }
            if r.is_err() {
                continue;
            }
            let sub: Vec<u16> = name[..len as usize].iter().copied().chain(std::iter::once(0)).collect();
            if let (Some(ns), Some(mount)) = (get(&sub, "UrlNamespace"), get(&sub, "MountPoint")) {
                let (ns, mount) = (ns.trim_end_matches('\0').trim().to_string(), mount.trim_end_matches('\0').trim().to_string());
                if !ns.is_empty() && !mount.is_empty() {
                    out.push((ns, PathBuf::from(mount)));
                }
            }
        }
        let _ = RegCloseKey(key);
    }
    out
}

/// One Office app's open files, read through IDispatch: Count, Item(i), FullName. Err = the app is there but did
/// not answer (busy: RPC_E_CALL_REJECTED, a modal dialog). Not running = Ok(empty).
fn app_documents(prog_id: &str, collection: &str) -> Result<Vec<String>, ()> {
    use windows::Win32::System::Com::{CLSIDFromProgID, DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPPARAMS, IDispatch};
    use windows::Win32::System::Ole::GetActiveObject;
    use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_DISPATCH, VT_I4, VariantClear};
    use windows::core::{GUID, IUnknown, Interface, PCWSTR};

    unsafe fn dispid(obj: &IDispatch, name: &str) -> Result<i32, ()> {
        let w = super::wide(name);
        let names = [PCWSTR(w.as_ptr())];
        let mut id = 0i32;
        unsafe { obj.GetIDsOfNames(&GUID::zeroed(), names.as_ptr(), 1, 0x0409, &mut id) }.map_err(|_| ())?;
        Ok(id)
    }
    /// Calls a property or method; the result VARIANT must be cleared by the caller.
    unsafe fn invoke(obj: &IDispatch, name: &str, flags: DISPATCH_FLAGS, arg: Option<i32>) -> Result<VARIANT, ()> {
        let id = unsafe { dispid(obj, name) }?;
        let mut args: Vec<VARIANT> = Vec::new();
        if let Some(i) = arg {
            let mut v = VARIANT::default();
            unsafe {
                (*v.Anonymous.Anonymous).vt = VT_I4;
                (*v.Anonymous.Anonymous).Anonymous.lVal = i;
            }
            args.push(v);
        }
        let params = DISPPARAMS { rgvarg: if args.is_empty() { std::ptr::null_mut() } else { args.as_mut_ptr() }, rgdispidNamedArgs: std::ptr::null_mut(), cArgs: args.len() as u32, cNamedArgs: 0 };
        let mut result = VARIANT::default();
        unsafe { obj.Invoke(id, &GUID::zeroed(), 0x0409, flags, &params, Some(&mut result), None, None) }.map_err(|_| ())?;
        Ok(result)
    }
    /// Takes the IDispatch out of a VT_DISPATCH result (owning it), clearing anything else.
    unsafe fn take_dispatch(mut v: VARIANT) -> Option<IDispatch> {
        unsafe {
            if (*v.Anonymous.Anonymous).vt == VT_DISPATCH {
                let d = std::mem::ManuallyDrop::take(&mut (*v.Anonymous.Anonymous).Anonymous.pdispVal);
                (*v.Anonymous.Anonymous).vt = windows::Win32::System::Variant::VT_EMPTY;
                d
            } else {
                let _ = VariantClear(&mut v);
                None
            }
        }
    }

    unsafe {
        let w = super::wide(prog_id);
        let Ok(clsid) = CLSIDFromProgID(PCWSTR(w.as_ptr())) else { return Ok(Vec::new()) }; // not installed
        let mut unk: Option<IUnknown> = None;
        if GetActiveObject(&clsid, None, &mut unk).is_err() {
            return Ok(Vec::new()); // not running (or not registered yet)
        }
        let Some(app) = unk.and_then(|u| u.cast::<IDispatch>().ok()) else { return Ok(Vec::new()) };
        let coll = take_dispatch(invoke(&app, collection, DISPATCH_PROPERTYGET, None)?).ok_or(())?;
        let mut count_v = invoke(&coll, "Count", DISPATCH_PROPERTYGET, None)?;
        let count = if (*count_v.Anonymous.Anonymous).vt == VT_I4 { (*count_v.Anonymous.Anonymous).Anonymous.lVal } else { 0 };
        let _ = VariantClear(&mut count_v);
        let mut out = Vec::new();
        for i in 1..=count.clamp(0, 64) {
            let Some(doc) = take_dispatch(invoke(&coll, "Item", DISPATCH_METHOD | DISPATCH_PROPERTYGET, Some(i))?) else { continue };
            let mut name = invoke(&doc, "FullName", DISPATCH_PROPERTYGET, None)?;
            if (*name.Anonymous.Anonymous).vt == VT_BSTR {
                out.push((*name.Anonymous.Anonymous).Anonymous.bstrVal.to_string());
            }
            let _ = VariantClear(&mut name);
            drop(doc);
        }
        drop(coll);
        drop(app);
        Ok(out)
    }
}

static BUSY: AtomicBool = AtomicBool::new(false);

/// The FullNames open in PowerPoint, Excel and Word. None = unknown (an app was busy, or the ask took over 3 s):
/// the caller keeps what it knew. The ask runs on its own MTA thread so a hung Office never stalls the caller.
pub fn open_documents() -> Option<Vec<String>> {
    if BUSY.swap(true, Ordering::SeqCst) {
        return None; // an earlier ask is still stuck in Office
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("lucent-office-docs".into()).spawn(move || {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
        let inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let mut all = Some(Vec::new());
        for (_, prog, coll) in APPS {
            match app_documents(prog, coll) {
                Ok(v) => {
                    if let Some(a) = all.as_mut() {
                        a.extend(v)
                    }
                }
                Err(()) => all = None,
            }
        }
        if inited {
            unsafe { CoUninitialize() };
        }
        BUSY.store(false, Ordering::SeqCst);
        let _ = tx.send(all);
    });
    if spawned.is_err() {
        BUSY.store(false, Ordering::SeqCst);
        return None;
    }
    rx.recv_timeout(Duration::from_secs(3)).ok().flatten()
}

/// Open Office documents as local paths (unmappable cloud documents dropped). None = unknown.
pub fn open_local_documents() -> Option<Vec<PathBuf>> {
    if !office_running() {
        return Some(Vec::new());
    }
    let names = open_documents()?;
    let mounts = if names.iter().any(|n| n.to_ascii_lowercase().starts_with("http")) { onedrive_mounts() } else { Vec::new() };
    Some(names.iter().filter_map(|n| map_full_name(n, &mounts)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mounts() -> Vec<(String, PathBuf)> {
        vec![
            ("https://penno365-my.sharepoint.com/personal/rl_upenn_edu/Documents".into(), PathBuf::from("C:\\Users\\richa\\OneDrive - PennO365")),
            (
                "https://penno365.sharepoint.com/sites/Starboard/Shared Documents/".into(),
                PathBuf::from("C:\\Users\\richa\\University of Pennsylvania\\2026 Starboard Value_CALM - Documents"),
            ),
            ("https://penno365.sharepoint.com/sites/Starboard/Shared%20Documents/Deep/".into(), PathBuf::from("C:\\Deep")),
            ("https://d.docs.live.net/abc123/".into(), PathBuf::from("C:\\Users\\richa\\OneDrive")),
        ]
    }

    #[test]
    fn sharepoint_urls_map_to_the_longest_matching_mount() {
        let m = mounts();
        assert_eq!(
            map_full_name("https://penno365-my.sharepoint.com/personal/rl_upenn_edu/Documents/Pitch%20Comp/Cruise_Capital_Deck_Ivy_v03.pptx", &m),
            Some(PathBuf::from("C:\\Users\\richa\\OneDrive - PennO365").join("Pitch Comp").join("Cruise_Capital_Deck_Ivy_v03.pptx"))
        );
        assert_eq!(
            map_full_name("https://PennO365.sharepoint.com/sites/Starboard/Shared%20Documents/Model.xlsx?web=1", &m),
            Some(PathBuf::from("C:\\Users\\richa\\University of Pennsylvania\\2026 Starboard Value_CALM - Documents").join("Model.xlsx"))
        );
        assert_eq!(map_full_name("https://penno365.sharepoint.com/sites/Starboard/Shared Documents/Deep/a.docx", &m), Some(PathBuf::from("C:\\Deep").join("a.docx")));
        assert_eq!(map_full_name("https://d.docs.live.net/abc123/Notes/x.docx", &m), Some(PathBuf::from("C:\\Users\\richa\\OneDrive").join("Notes").join("x.docx")));
        assert_eq!(map_full_name("https://example.com/a.pptx", &m), None);
        assert_eq!(map_full_name("https://d.docs.live.net/abc123/../x.docx", &m), None);
        assert_eq!(map_full_name("C:\\Decks\\Deck.pptx", &m), Some(PathBuf::from("C:\\Decks\\Deck.pptx")));
        assert_eq!(percent_decode("a%2"), "a%2");
        assert_eq!(percent_decode("%E4%B8%AD%20x"), "中 x");
    }

    #[test]
    fn a_path_is_inside_a_root_only_on_whole_components() {
        let root = Path::new("C:\\Users\\richa\\OneDrive - PennO365\\Pitch Comp");
        assert_eq!(relative_to(root, Path::new("c:\\users\\RICHA\\OneDrive - PennO365\\Pitch Comp\\v3\\Deck.pptx")), Some("v3/Deck.pptx".into()));
        assert_eq!(relative_to(root, Path::new("C:\\Users\\richa\\OneDrive - PennO365\\Pitch Comp 2\\Deck.pptx")), None);
        assert_eq!(relative_to(root, root), None);
    }
}
