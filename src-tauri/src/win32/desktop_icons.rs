//! Desktop icon positions kept across a taskbar auto-hide change. Hiding or restoring the taskbar resizes the work
//! area, and Explorer then re-flows the desktop icons into the new space (reported: shortcuts shuffled on every
//! Herzbar start). The positions are read just before the change and written back once Explorer has re-flowed.
//! Through the shell's own desktop view (`IShellWindows` -> `IFolderView`), never Explorer's memory. With « Auto
//! arrange icons » on, Explorer places them itself and nothing is written.

use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IEnumIDList, IFolderView, IShellBrowser, IShellFolder, IShellWindows, ILGetSize, SHGDN_FORPARSING, SHGDN_INFOLDER, SHGDNF, SID_STopLevelBrowser, SVGIO_ALLVIEW,
    SVSI_POSITIONITEM, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows, StrRetToStrW,
};
use windows::core::Interface;

/// Each desktop item (its ID list, copied) and where it sat.
pub struct Layout {
    items: Vec<(Vec<u8>, POINT)>,
}

/// Runs `f` on a fresh STA thread with the desktop's folder view (COM objects never cross threads).
fn on_desktop<T: Send + 'static>(f: impl FnOnce(&IFolderView) -> Option<T> + Send + 'static) -> Option<T> {
    std::thread::Builder::new()
        .name("lucent-desktop-icons".into())
        .spawn(move || unsafe {
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                return None;
            }
            let view = (|| {
                let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).ok()?;
                let (loc, root) = (VARIANT::from(0i32), VARIANT::default()); // CSIDL_DESKTOP
                let mut hwnd = 0i32;
                let provider: IServiceProvider = windows.FindWindowSW(&loc, &root, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH).ok()?.cast().ok()?;
                let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser).ok()?;
                browser.QueryActiveShellView().ok()?.cast::<IFolderView>().ok()
            })();
            let out = view.and_then(|v| f(&v));
            CoUninitialize();
            out
        })
        .ok()?
        .join()
        .ok()
        .flatten()
}

/// S_OK = auto-arrange on. Raw HRESULT: the wrapper also counts S_FALSE (off) as success.
unsafe fn auto_arranged(view: &IFolderView) -> bool {
    unsafe { (Interface::vtable(view).GetAutoArrange)(view.as_raw()) == windows::Win32::Foundation::S_OK }
}

/// Reads every desktop icon's position; `None` when auto-arrange is on or the desktop view is unreachable.
pub fn snapshot() -> Option<Layout> {
    on_desktop(|view| unsafe {
        if auto_arranged(view) {
            return None; // Explorer owns the positions
        }
        let list: IEnumIDList = view.Items(SVGIO_ALLVIEW).ok()?;
        let mut items = Vec::new();
        loop {
            let mut one = [std::ptr::null_mut::<ITEMIDLIST>()];
            let mut fetched = 0u32;
            if list.Next(&mut one, Some(&mut fetched)).is_err() || fetched == 0 || items.len() >= 10_000 {
                break;
            }
            let pidl = one[0];
            let size = ILGetSize(Some(pidl)) as usize;
            if let (Ok(point), true) = (view.GetItemPosition(pidl), size >= 2) {
                items.push((std::slice::from_raw_parts(pidl as *const u8, size).to_vec(), point));
            }
            CoTaskMemFree(Some(pidl as _));
        }
        (!items.is_empty()).then_some(Layout { items })
    })
}

impl Layout {
    #[cfg(test)]
    pub fn positions(&self) -> Vec<(i32, i32)> {
        self.items.iter().map(|(_, p)| (p.x, p.y)).collect()
    }

    /// Puts every icon back where it was (items removed meanwhile are skipped by the shell), unless auto-arrange came on.
    pub fn reapply(&self) {
        let items: Vec<(Vec<u8>, POINT)> = self.items.clone();
        on_desktop(move |view| unsafe {
            if auto_arranged(view) {
                return Some(());
            }
            for (pidl, point) in &items {
                let p = pidl.as_ptr() as *const ITEMIDLIST;
                let _ = view.SelectAndPositionItems(1, &p, Some(point), SVSI_POSITIONITEM.0 as u32);
            }
            Some(())
        });
    }

    /// Explorer re-flows a moment after the work area changes, sometimes twice: write back after each `delays_ms`.
    pub fn settle(&self, delays_ms: &[u64]) {
        for &ms in delays_ms {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            self.reapply();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Positions by name (build 192): one icon layout per display setup, see setup_layouts.rs
// ---------------------------------------------------------------------------------------------

/// One desktop icon by its name in the desktop folder (« Chrome.lnk », a file name, a shell item's parsing name) and
/// where it sits, in the desktop view's own coordinates. Names, unlike ID lists, are the same after a restart.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Named {
    pub name: String,
    pub x: i32,
    pub y: i32,
}

/// Pure. Which current icons move, and where: (index in `current`, x, y). Icons pair with saved ones of the same
/// name, in order when a name occurs twice (a shortcut on both the user's and the public desktop); an icon with no
/// saved place, or already on it, is left alone.
pub fn moves(current: &[Named], saved: &[Named]) -> Vec<(usize, i32, i32)> {
    let mut used = vec![false; saved.len()];
    let mut out = Vec::new();
    for (i, icon) in current.iter().enumerate() {
        if let Some(j) = saved.iter().enumerate().position(|(j, s)| !used[j] && s.name.eq_ignore_ascii_case(&icon.name)) {
            used[j] = true;
            if (saved[j].x, saved[j].y) != (icon.x, icon.y) {
                out.push((i, saved[j].x, saved[j].y));
            }
        }
    }
    out
}

/// Pure. A tidy grid for `names`: sorted by name (case ignored), filling columns top to bottom from `origin`, as
/// many rows as fit `height` at this `spacing`. One position per name, in the order of `names`.
pub fn grid(names: &[String], origin: (i32, i32), height: i32, spacing: (i32, i32)) -> Vec<(i32, i32)> {
    let (sx, sy) = (spacing.0.max(1), spacing.1.max(1));
    let rows = (height / sy).max(1) as usize;
    let mut order: Vec<usize> = (0..names.len()).collect();
    order.sort_by_key(|&i| names[i].to_lowercase());
    let mut out = vec![(0, 0); names.len()];
    for (slot, i) in order.into_iter().enumerate() {
        out[i] = (origin.0 + (slot / rows) as i32 * sx, origin.1 + (slot % rows) as i32 * sy);
    }
    out
}

/// Every desktop item: its ID list (owned by the caller: `CoTaskMemFree`), its name and where it sits.
unsafe fn items(view: &IFolderView) -> Vec<(*mut ITEMIDLIST, Named)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(folder) = view.GetFolder::<IShellFolder>() else { return out };
        let Ok(list) = view.Items::<IEnumIDList>(SVGIO_ALLVIEW) else { return out };
        loop {
            let mut one = [std::ptr::null_mut::<ITEMIDLIST>()];
            let mut fetched = 0u32;
            if list.Next(&mut one, Some(&mut fetched)).is_err() || fetched == 0 || out.len() >= 10_000 {
                break;
            }
            let pidl = one[0];
            let mut raw = std::mem::zeroed();
            let mut text = windows::core::PWSTR::null();
            let named = folder.GetDisplayNameOf(pidl, SHGDNF(SHGDN_FORPARSING.0 | SHGDN_INFOLDER.0), &mut raw).is_ok() && StrRetToStrW(&mut raw, Some(pidl), &mut text).is_ok() && !text.is_null();
            let name = if named { text.to_string().unwrap_or_default() } else { String::new() };
            if !text.is_null() {
                CoTaskMemFree(Some(text.0 as _));
            }
            match (view.GetItemPosition(pidl), name.is_empty()) {
                (Ok(point), false) => out.push((pidl, Named { name, x: point.x, y: point.y })),
                _ => CoTaskMemFree(Some(pidl as _)),
            }
        }
    }
    out
}

unsafe fn release(list: Vec<(*mut ITEMIDLIST, Named)>) {
    for (pidl, _) in list {
        unsafe { CoTaskMemFree(Some(pidl as _)) };
    }
}

/// Where every desktop icon sits, by name; `None` when auto-arrange is on or the desktop view is unreachable.
pub fn named() -> Option<Vec<Named>> {
    on_desktop(|view| unsafe {
        if auto_arranged(view) {
            return None;
        }
        let list = items(view);
        let out: Vec<Named> = list.iter().map(|(_, n)| n.clone()).collect();
        release(list);
        (!out.is_empty()).then_some(out)
    })
}

/// Puts the icons that have a saved place back on it. Returns how many moved; `None` when auto-arrange is on or the
/// desktop view is unreachable.
pub fn place_named(saved: Vec<Named>) -> Option<usize> {
    on_desktop(move |view| unsafe {
        if auto_arranged(view) {
            return None;
        }
        let list = items(view);
        let current: Vec<Named> = list.iter().map(|(_, n)| n.clone()).collect();
        let mut moved = 0;
        for (i, x, y) in moves(&current, &saved) {
            let p = list[i].0 as *const ITEMIDLIST;
            if view.SelectAndPositionItems(1, &p, Some(&POINT { x, y }), SVSI_POSITIONITEM.0 as u32).is_ok() {
                moved += 1;
            }
        }
        release(list);
        Some(moved)
    })
}

/// « Tidy now » for the icons: all of them into a grid sorted by name, from `origin` (the desktop view's
/// coordinates), `height` px tall, at the view's own icon spacing. Returns how many there are.
pub fn tidy(origin: (i32, i32), height: i32) -> Option<usize> {
    on_desktop(move |view| unsafe {
        if auto_arranged(view) {
            return None;
        }
        let mut spacing = POINT::default();
        if view.GetSpacing(&mut spacing).is_err() || spacing.x <= 0 || spacing.y <= 0 {
            return None;
        }
        let list = items(view);
        let names: Vec<String> = list.iter().map(|(_, n)| n.name.clone()).collect();
        for ((pidl, _), (x, y)) in list.iter().zip(grid(&names, origin, height, (spacing.x, spacing.y))) {
            let p = *pidl as *const ITEMIDLIST;
            let _ = view.SelectAndPositionItems(1, &p, Some(&POINT { x, y }), SVSI_POSITIONITEM.0 as u32);
        }
        let n = list.len();
        release(list);
        Some(n)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon(name: &str, x: i32, y: i32) -> Named {
        Named { name: name.into(), x, y }
    }

    #[test]
    fn icons_go_back_by_name_and_only_the_ones_that_moved() {
        let saved = [icon("Chrome.lnk", 0, 0), icon("Notes.txt", 0, 100), icon("Chrome.lnk", 0, 200), icon("Gone.lnk", 500, 500)];
        // Explorer re-flowed them; a new file appeared; the second Chrome shortcut is where it was saved.
        let current = [icon("notes.txt", 300, 0), icon("New.pdf", 0, 0), icon("Chrome.lnk", 0, 100), icon("Chrome.lnk", 0, 200)];
        assert_eq!(moves(&current, &saved), vec![(0, 0, 100), (2, 0, 0)]);
        assert_eq!(moves(&saved, &saved), vec![]);
    }

    #[test]
    fn the_tidy_grid_fills_columns_in_name_order() {
        let names: Vec<String> = ["zoom", "Arc", "chrome", "Brave", "delta"].iter().map(|s| s.to_string()).collect();
        // 250 px tall at 100 px a row: two rows per column, starting at (10, 900).
        assert_eq!(grid(&names, (10, 900), 250, (80, 100)), vec![(170, 900), (10, 900), (90, 900), (10, 1000), (90, 1000)]);
        // A height smaller than one row still gives one row.
        assert_eq!(grid(&names[..2], (0, 0), 10, (80, 100)), vec![(80, 0), (0, 0)]);
    }

    /// Live round trip on this PC's desktop: positions read, written back unchanged, read again (moves nothing).
    #[test]
    #[ignore]
    fn the_desktop_layout_round_trips() {
        let before = snapshot().expect("desktop icons readable (auto-arrange off)");
        before.reapply();
        let after = snapshot().expect("readable again");
        let pts = |l: &Layout| l.items.iter().map(|(_, p)| (p.x, p.y)).collect::<Vec<_>>();
        assert_eq!(pts(&before), pts(&after));
        println!("{} icons kept", before.items.len());
    }
}
