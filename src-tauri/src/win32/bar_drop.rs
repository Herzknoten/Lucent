//! Files dragged onto the bar (Richard, 2026-12-09: « nothing pops up », the no-entry cursor over the whole bar).
//!
//! Tauri's own handler (wry) registers its drop target on the webview's child windows that exist when the webview is
//! created. The docks are created hidden, and WebView2 creates or replaces its render windows later; those got no
//! Tauri target, WebView2's own external drop is off, so Windows refused every drop. `rearm` registers a target on
//! every current child of each dock once it is up, and emits the very events Tauri's JS listens to
//! (`tauri://drag-enter|over|drop|leave` to that webview), so `onDragDropEvent` (drop verbs, app icons, the Shelf)
//! works unchanged.

use std::cell::Cell;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use serde_json::json;
use tauri::{AppHandle, Emitter, EventTarget, Manager};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, POINTL};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::EnumChildWindows;
use windows::core::{BOOL, implement};

#[implement(IDropTarget)]
struct BarDropTarget {
    app: AppHandle,
    label: String,
    /// The dock's top-level window: positions are reported in its client coordinates, like Tauri's.
    top: HWND,
    valid: Cell<bool>,
}

fn paths_of(data: Option<&IDataObject>) -> Vec<PathBuf> {
    let Some(data) = data else { return Vec::new() };
    let format = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    let mut out = Vec::new();
    unsafe {
        let Ok(mut medium) = data.GetData(&format) else { return out };
        let hdrop = HDROP(medium.u.hGlobal.0 as _);
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            DragQueryFileW(hdrop, i, Some(&mut buf));
            out.push(OsString::from_wide(&buf[..len]).into());
        }
        ReleaseStgMedium(&mut medium);
    }
    out
}

impl BarDropTarget {
    fn position(&self, pt: &POINTL) -> serde_json::Value {
        let mut p = POINT { x: pt.x, y: pt.y };
        let _ = unsafe { ScreenToClient(self.top, &mut p) };
        json!({ "x": p.x as f64, "y": p.y as f64 })
    }

    fn emit(&self, event: &str, payload: serde_json::Value) {
        let _ = self.app.emit_to(EventTarget::webview(&self.label), event, payload);
    }
}

#[allow(non_snake_case)]
impl IDropTarget_Impl for BarDropTarget_Impl {
    fn DragEnter(&self, data: windows::core::Ref<'_, IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let paths = paths_of(data.as_ref());
        self.valid.set(!paths.is_empty());
        if self.valid.get() {
            self.emit("tauri://drag-enter", json!({ "paths": paths, "position": self.position(pt) }));
        }
        unsafe { *effect = if self.valid.get() { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        if self.valid.get() {
            self.emit("tauri://drag-over", json!({ "position": self.position(pt) }));
        }
        unsafe { *effect = if self.valid.get() { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        if self.valid.replace(false) {
            self.emit("tauri://drag-leave", json!(null));
        }
        Ok(())
    }

    fn Drop(&self, data: windows::core::Ref<'_, IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        if self.valid.replace(false) {
            let paths = paths_of(data.as_ref());
            self.emit("tauri://drag-drop", json!({ "paths": paths, "position": self.position(pt) }));
            unsafe { *effect = DROPEFFECT_COPY };
        }
        Ok(())
    }
}

/// Every child window of `top`, recursively.
fn children(top: HWND) -> Vec<HWND> {
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
        out.push(hwnd);
        true.into()
    }
    let mut out: Vec<HWND> = Vec::new();
    let _ = unsafe { EnumChildWindows(Some(top), Some(collect), LPARAM(&mut out as *mut Vec<HWND> as isize)) };
    out
}

/// Register the bar's drop target on every child of every dock, replacing what is there (Tauri's own target on the
/// children it saw, WebView2's on the rest). Runs on the main thread (OLE wants the window's thread). Idempotent.
pub fn rearm(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        for (label, window) in handle.webview_windows() {
            if !super::window_manager::is_dock_label(&label) {
                continue;
            }
            let Ok(raw) = window.hwnd() else { continue };
            let top = HWND(raw.0 as *mut core::ffi::c_void);
            let mut armed = 0;
            for child in children(top) {
                let target: IDropTarget = BarDropTarget { app: handle.clone(), label: label.clone(), top, valid: Cell::new(false) }.into();
                unsafe {
                    let _ = RevokeDragDrop(child);
                    if RegisterDragDrop(child, &target).is_ok() {
                        armed += 1;
                    }
                }
            }
            crate::diagnostics::action("drop", &format!("{label}: drop target on {armed} child windows"));
        }
    });
}

/// Arm now and again a little later: WebView2 may still be creating its windows right after startup.
pub fn arm_after_startup(app: AppHandle) {
    std::thread::spawn(move || {
        for wait in [3u64, 12, 45] {
            std::thread::sleep(std::time::Duration::from_secs(wait));
            rearm(&app);
        }
    });
}
