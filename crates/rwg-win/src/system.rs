//! The system settings a document follows (ADR-0221): Windows' caret blink
//! time, its animation effects and its dark / light apps setting. The host
//! reads them once and keeps them here; its hidden window hears
//! `WM_SETTINGCHANGE` (a message-only window doesn't get broadcasts), reads
//! them again and, when they changed, tells every window, which applies
//! them to its document ([`apply`]). A new window takes them from here too
//! ([`crate::window::prepare`]).

use std::cell::Cell;
use std::time::Duration;

use rwg_engine::Document;

/// What a document takes from the system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    /// `GetCaretBlinkTime`; `None` when the caret doesn't blink (Settings >
    /// Accessibility > Text cursor) - what `caret-blink-time: auto` means
    /// (ADR-0144)
    pub caret_blink: Option<Duration>,
    /// "Animation effects" (`SPI_GETCLIENTAREAANIMATION`): the smooth wheel
    /// (ADR-0111) and `prefers-reduced-motion` (ADR-0114)
    pub animates: bool,
    /// apps in dark mode: `prefers-color-scheme` (ADR-0200) and the native
    /// caption buttons' tint
    pub dark: bool,
}

impl Settings {
    /// The system's settings now.
    fn read() -> Settings {
        Settings {
            caret_blink: caret_blink(),
            animates: animates(),
            dark: rwg_immersive::apps_use_dark_theme(),
        }
    }
}

thread_local! {
    static CURRENT: Cell<Option<Settings>> = const { Cell::new(None) };
}

/// The settings as last read: once, on first use; again when they change
/// ([`refresh`]).
pub(crate) fn current() -> Settings {
    CURRENT.with(|c| {
        c.get().unwrap_or_else(|| {
            let s = Settings::read();
            c.set(Some(s));
            s
        })
    })
}

/// Read the settings again (a `WM_SETTINGCHANGE`); whether they changed.
pub(crate) fn refresh() -> bool {
    let now = Settings::read();
    CURRENT.with(|c| c.replace(Some(now)) != Some(now))
}

/// Apply `s` to `doc`: the caret blink, the smooth wheel and reduced motion
/// always, the dark scheme unless the window fixes it (`fixed_dark`:
/// `type=system-light` / `-dark`). Whether a repaint is due.
pub(crate) fn apply(doc: &mut Document, s: Settings, fixed_dark: Option<bool>) -> bool {
    doc.set_smooth_wheel(s.animates);
    // `|`, not `||`: every setting is applied
    doc.set_system_caret_blink(s.caret_blink)
        | doc.set_reduced_motion(!s.animates)
        | doc.set_dark_mode(fixed_dark.unwrap_or(s.dark))
}

/// The system's caret blink time.
fn caret_blink() -> Option<Duration> {
    // SAFETY: no arguments, returns a plain value
    let ms = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCaretBlinkTime() };
    (ms != 0 && ms != u32::MAX).then(|| Duration::from_millis(ms.into()))
}

/// Windows' animation effects; on when they can't be read.
fn animates() -> bool {
    let mut on = windows::core::BOOL(1);
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to `pvParam`.
    let ok = unsafe {
        windows::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(
            windows::Win32::UI::WindowsAndMessaging::SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut _ as *mut core::ffi::c_void),
            Default::default(),
        )
    };
    ok.is_err() || on.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change of settings reaches the document - each one on its own
    /// asks for a repaint, the dark scheme unless the window fixes it -
    /// and applying the same again asks for none.
    #[test]
    fn apply_hands_the_settings_to_a_document() {
        let mut doc = Document::new();
        doc.load_html("<p>x</p>");
        let light = Settings {
            caret_blink: Some(Duration::from_millis(500)),
            animates: true,
            dark: false,
        };
        apply(&mut doc, light, None);
        assert!(!apply(&mut doc, light, None), "nothing changed");
        assert!(!doc.dark_mode());

        let blink = Settings {
            caret_blink: Some(Duration::from_millis(300)),
            ..light
        };
        assert!(apply(&mut doc, blink, None), "the caret blink");
        let still = Settings {
            animates: false,
            ..blink
        };
        assert!(apply(&mut doc, still, None), "reduced motion");
        let dark = Settings {
            dark: true,
            ..still
        };
        assert!(apply(&mut doc, dark, None), "dark");
        assert!(doc.dark_mode());
        assert!(apply(&mut doc, dark, Some(false)), "fixed light");
        assert!(!doc.dark_mode());
        assert!(!apply(&mut doc, dark, Some(false)));
    }
}
