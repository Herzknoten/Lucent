//! The Keyboard tile's 中 / 英 is a mirror of Windows' own input indicator (Richard, 2026-12-09: « can't you just
//! mirror what the Windows original bar shows »). Windows' tray keeps two buttons for a CJK keyboard, found through UI
//! Automation under Shell_TrayWnd (AutomationId "SystemTrayIcon"):
//!   * the mode button: "Tray Input Indicator Chinese Mode\n\nRight-click…" (or "English Mode"), present only while
//!     the foreground window has a CJK IME;
//!   * the language button: "Tray Input Indicator Chinese (Simplified, …)\nMicrosoft Pinyin\n…".
//! A dedicated MTA thread subscribes to Name changes and structure changes under the tray (no polling, no message
//! into any app) and, when the mode it reads changes, tells the sentinel to push the label at once.
//! The strings follow the Windows display language: matching is loose (the first line ends in "Mode"; Latin-mode
//! words are listed), and an unknown mode string is logged.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use parking_lot::Mutex;

const PREFIX: &str = "Tray Input Indicator";

/// What one tray button's name says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Button {
    /// The IME mode button: types its native script (true) or Latin (false).
    Mode(bool),
    /// The language button (or a mode word we do not know).
    Language,
}

/// Words that mean the IME is typing Latin letters.
const LATIN: [&str; 5] = ["english", "alphanumeric", "half-width alphanumeric", "full-width alphanumeric", "latin"];

/// Parse a tray button's name; None for anything that is not the input indicator.
pub fn classify(name: &str) -> Option<Button> {
    let first = name.lines().next()?.trim();
    let rest = first.strip_prefix(PREFIX)?.trim();
    let lower = rest.to_lowercase();
    if let Some(mode) = lower.strip_suffix(" mode").or_else(|| (lower == "mode").then_some("")) {
        let latin = LATIN.iter().any(|w| mode.trim() == *w || mode.trim().starts_with(&format!("{w} ")));
        return Some(Button::Mode(!latin));
    }
    // Japanese IME indicators name the mode itself.
    if LATIN.iter().any(|w| lower == *w) {
        return Some(Button::Mode(false));
    }
    if ["hiragana", "katakana", "full-width katakana", "half-width katakana", "hangul"].contains(&lower.as_str()) {
        return Some(Button::Mode(true));
    }
    Some(Button::Language)
}

/// The mode the indicator shows, from every input indicator button's name: None when no mode button is there.
pub fn mode_of(names: &[String]) -> Option<bool> {
    names.iter().find_map(|n| match classify(n) {
        Some(Button::Mode(native)) => Some(native),
        _ => None,
    })
}

static MODE: Mutex<Option<bool>> = Mutex::new(None);
static WAKE: Mutex<Option<Sender<()>>> = Mutex::new(None);

/// The IME mode Windows' indicator shows right now (None: no mode button, or the watcher is not running).
pub fn native_mode() -> Option<bool> {
    *MODE.lock()
}

/// Read again now (a foreground change: the indicator may have moved without a Name event).
pub fn refresh() {
    if let Some(tx) = WAKE.lock().as_ref() {
        let _ = tx.send(());
    }
}

#[cfg(windows)]
mod uia {
    use super::*;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, SAFEARRAY};
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement, IUIAutomationPropertyChangedEventHandler,
        IUIAutomationPropertyChangedEventHandler_Impl, IUIAutomationStructureChangedEventHandler, IUIAutomationStructureChangedEventHandler_Impl,
        StructureChangeType, TreeScope_Descendants, TreeScope_Subtree, UIA_AutomationIdPropertyId, UIA_NamePropertyId, UIA_PROPERTY_ID,
    };
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsWindow};
    use windows::core::{BSTR, Ref, implement, w};

    /// Wakes the watcher thread; the work happens there, never inside UIA's callback.
    #[implement(IUIAutomationPropertyChangedEventHandler, IUIAutomationStructureChangedEventHandler)]
    struct Poke(Sender<()>);

    #[allow(non_snake_case)]
    impl IUIAutomationPropertyChangedEventHandler_Impl for Poke_Impl {
        fn HandlePropertyChangedEvent(&self, _sender: Ref<IUIAutomationElement>, _id: UIA_PROPERTY_ID, value: &VARIANT) -> windows::core::Result<()> {
            // Name changes under the tray include the clock every minute: only the indicator's matter.
            if BSTR::try_from(value).map(|b| b.to_string().starts_with(PREFIX)).unwrap_or(true) {
                let _ = self.0.send(());
            }
            Ok(())
        }
    }

    #[allow(non_snake_case)]
    impl IUIAutomationStructureChangedEventHandler_Impl for Poke_Impl {
        fn HandleStructureChangedEvent(&self, _sender: Ref<IUIAutomationElement>, _change: StructureChangeType, _id: *const SAFEARRAY) -> windows::core::Result<()> {
            let _ = self.0.send(());
            Ok(())
        }
    }

    fn names(uia: &IUIAutomation, tray: &IUIAutomationElement, cond: &IUIAutomationCondition) -> Vec<String> {
        let mut out = Vec::new();
        unsafe {
            if let Ok(all) = tray.FindAll(TreeScope_Descendants, cond) {
                for i in 0..all.Length().unwrap_or(0) {
                    if let Ok(name) = all.GetElement(i).and_then(|e| e.CurrentName()) {
                        let name = name.to_string();
                        if name.starts_with(PREFIX) {
                            out.push(name);
                        }
                    }
                }
            }
        }
        let _ = uia;
        out
    }

    pub fn run(on_change: impl Fn() + Send + 'static) {
        let (tx, rx): (Sender<()>, Receiver<()>) = channel();
        *WAKE.lock() = Some(tx.clone());
        let _ = std::thread::Builder::new().name("lucent-ime-indicator".into()).spawn(move || unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return;
            }
            let Ok(uia) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) else { return };
            let Ok(cond) = uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from("SystemTrayIcon"))) else { return };
            let mut unknown_logged = false;
            loop {
                // (Re)attach to the taskbar: after an Explorer restart Shell_TrayWnd is a new window.
                let tray_hwnd: HWND = FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default();
                let tray = (!tray_hwnd.is_invalid()).then(|| uia.ElementFromHandle(tray_hwnd).ok()).flatten();
                let Some(tray) = tray else {
                    *MODE.lock() = None;
                    std::thread::sleep(Duration::from_secs(30));
                    continue;
                };
                let handler: IUIAutomationPropertyChangedEventHandler = Poke(tx.clone()).into();
                let structure: IUIAutomationStructureChangedEventHandler = Poke(tx.clone()).into();
                let _ = uia.AddPropertyChangedEventHandlerNativeArray(&tray, TreeScope_Subtree, None, &handler, &[UIA_NamePropertyId]);
                let _ = uia.AddStructureChangedEventHandler(&tray, TreeScope_Subtree, None, &structure);
                crate::diagnostics::action("keyboard", "mirroring Windows' input indicator");
                let mut reported = false;
                loop {
                    let found = names(&uia, &tray, &cond);
                    if !reported {
                        reported = true;
                        crate::diagnostics::action("keyboard", &format!("indicator reachable={}", if found.is_empty() { "no" } else { "yes" }));
                    }
                    let mode = mode_of(&found);
                    if mode.is_none() && !unknown_logged && found.iter().any(|n| n.lines().next().is_some_and(|l| l.trim_end().ends_with("Mode"))) {
                        unknown_logged = true;
                        crate::diagnostics::action("keyboard", &format!("indicator mode not understood: {:?}", found));
                    }
                    let changed = {
                        let mut m = MODE.lock();
                        let changed = *m != mode;
                        *m = mode;
                        changed
                    };
                    if changed {
                        on_change();
                    }
                    // Block until UIA pokes; a 5 min ceiling notices a taskbar that went away without an event.
                    match rx.recv_timeout(Duration::from_secs(300)) {
                        Ok(()) => {
                            // A burst (both buttons rename together): settle, then read once.
                            std::thread::sleep(Duration::from_millis(15));
                            while rx.try_recv().is_ok() {}
                        }
                        Err(_) if !IsWindow(Some(tray_hwnd)).as_bool() => break,
                        Err(_) => {}
                    }
                    if !IsWindow(Some(tray_hwnd)).as_bool() {
                        break;
                    }
                }
                let _ = uia.RemoveAllEventHandlers();
                std::thread::sleep(Duration::from_secs(2));
            }
        });
    }
}

static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Start mirroring (once); `on_change` runs on the watcher thread when the shown mode changes.
#[cfg(windows)]
pub fn start(on_change: impl Fn() + Send + 'static) {
    if !STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        uia::run(on_change);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_indicator_names_give_the_mode() {
        let mode_zh = "Tray Input Indicator Chinese Mode\n\nRight-click for more options".to_string();
        let mode_en = "Tray Input Indicator English Mode\n\nRight-click for more options".to_string();
        let lang = "Tray Input Indicator Chinese (Simplified, Mainland China)\nMicrosoft Pinyin\n\nTo switch input methods, press Windows key + space.".to_string();
        assert_eq!(classify(&mode_zh), Some(Button::Mode(true)));
        assert_eq!(classify(&mode_en), Some(Button::Mode(false)));
        assert_eq!(classify(&lang), Some(Button::Language));
        assert_eq!(classify("Volume 40%"), None);
        assert_eq!(mode_of(&[lang.clone(), mode_en.clone()]), Some(false));
        assert_eq!(mode_of(&[mode_zh, lang.clone()]), Some(true));
        // An English window: no mode button.
        assert_eq!(mode_of(&[lang]), None);
        assert_eq!(classify("Tray Input Indicator Hiragana"), Some(Button::Mode(true)));
        assert_eq!(classify("Tray Input Indicator Half-width Alphanumeric"), Some(Button::Mode(false)));
    }
}
