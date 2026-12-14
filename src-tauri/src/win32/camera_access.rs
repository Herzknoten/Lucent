//! The « Audio & Video » page's camera preview runs in the dock's own webview (`getUserMedia`). WebView2 would ask
//! for camera permission with a prompt over the dock: Herzbar's own pages are allowed instead (camera only; any
//! other page or permission keeps WebView2's default).

use std::collections::HashSet;

use parking_lot::Mutex;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_CAMERA, COREWEBVIEW2_PERMISSION_STATE_ALLOW,
};
use webview2_com::PermissionRequestedEventHandler;
use windows::core::{Interface, PWSTR};

static HOOKED: Mutex<Option<HashSet<usize>>> = Mutex::new(None);

/// Herzbar's own origin (packaged build, or the dev server).
pub fn own_page(uri: &str) -> bool {
    ["http://tauri.localhost/", "https://tauri.localhost/", "tauri://localhost/", "http://localhost:"].iter().any(|p| uri.starts_with(p))
}

/// Called on every page load of a dock window; hooks each webview once.
pub fn allow_on(webview: &tauri::Webview) {
    if !super::window_manager::is_dock_label(webview.label()) {
        return;
    }
    let _ = webview.with_webview(|platform| unsafe {
        let Ok(core) = platform.controller().CoreWebView2() else { return };
        let key = core.as_raw() as usize;
        if !HOOKED.lock().get_or_insert_with(HashSet::new).insert(key) {
            return;
        }
        let handler = PermissionRequestedEventHandler::create(Box::new(|_sender, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
            args.PermissionKind(&mut kind)?;
            if kind != COREWEBVIEW2_PERMISSION_KIND_CAMERA {
                return Ok(());
            }
            let mut raw = PWSTR::null();
            args.Uri(&mut raw)?;
            let uri = raw.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(raw.0 as *const _));
            if own_page(&uri) {
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?;
            }
            Ok(())
        }));
        let mut token = Default::default();
        let _ = core.add_PermissionRequested(&handler, &mut token);
    });
}
