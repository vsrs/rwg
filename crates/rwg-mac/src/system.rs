//! The system settings a document follows (ADR-0221, ADR-0245): the
//! caret's blink, Reduce Motion, the dark / light appearance and the system
//! colours (`AccentColor`, `Highlight`, ..., ADR-0257). The host reads them
//! once and keeps them here; when the appearance changes
//! (`AppleInterfaceThemeChangedNotification`), the accessibility display
//! options do or the colours do (the accent, `NSSystemColorsDidChange`), it
//! reads them again and every window applies them to its document
//! ([`apply`]). A new window takes them from here too.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::Duration;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAppearance, NSColor, NSColorSpace};
use objc2_app_kit::{
    NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSWorkspace,
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
};
use objc2_foundation::{
    NSArray, NSDistributedNotificationCenter, NSNotification, NSOperationQueue, NSString,
    NSUserDefaults,
};
use rwg_engine::{Document, SystemColors};
use rwg_value::Color;

/// What a document takes from the system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    /// the insertion point's blink - what `caret-blink-time: auto` means
    /// (ADR-0144); `None`: it doesn't blink
    pub caret_blink: Option<Duration>,
    /// Reduce Motion is off: the smooth wheel (ADR-0111), no
    /// `prefers-reduced-motion` (ADR-0114)
    pub animates: bool,
    /// the system appearance is dark: `prefers-color-scheme` (ADR-0200)
    pub dark: bool,
}

/// AppKit's own blink period when the user set none (ms on, as long off).
const DEFAULT_BLINK_MS: isize = 560;

impl Settings {
    fn read(mtm: MainThreadMarker) -> Settings {
        Settings {
            caret_blink: caret_blink(),
            animates: !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion(),
            dark: dark(mtm),
        }
    }
}

thread_local! {
    static CURRENT: Cell<Option<Settings>> = const { Cell::new(None) };
    /// the system colours, light and dark, as last read
    static COLORS: RefCell<Option<Rc<(SystemColors, SystemColors)>>> = const { RefCell::new(None) };
}

/// The system colours for a light page and a dark one, as last read.
pub(crate) fn colors() -> Rc<(SystemColors, SystemColors)> {
    COLORS.with(|c| {
        c.borrow_mut()
            .get_or_insert_with(|| Rc::new(read_colors()))
            .clone()
    })
}

/// AppKit's colours under each appearance (ADR-0257).
fn read_colors() -> (SystemColors, SystemColors) {
    // SAFETY: constants AppKit exports
    let (aqua, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    let under = |name| {
        let out = RefCell::new(SystemColors::default());
        if let Some(a) = NSAppearance::appearanceNamed(name) {
            let block = block2::StackBlock::new(|| *out.borrow_mut() = appkit_colors());
            a.performAsCurrentDrawingAppearance(&block);
        }
        out.into_inner()
    };
    (under(aqua), under(dark))
}

/// The colours as the current drawing appearance resolves them.
fn appkit_colors() -> SystemColors {
    let c = |n: objc2::rc::Retained<NSColor>| srgb(&n);
    SystemColors {
        accent_color: c(NSColor::controlAccentColor()),
        accent_color_text: c(NSColor::alternateSelectedControlTextColor()),
        active_text: c(NSColor::linkColor()),
        button_border: c(NSColor::separatorColor()),
        button_face: c(NSColor::controlColor()),
        button_text: c(NSColor::controlTextColor()),
        canvas: c(NSColor::textBackgroundColor()),
        canvas_text: c(NSColor::textColor()),
        field: c(NSColor::controlBackgroundColor()),
        field_text: c(NSColor::controlTextColor()),
        gray_text: c(NSColor::disabledControlTextColor()),
        highlight: c(NSColor::selectedTextBackgroundColor()),
        highlight_text: c(NSColor::selectedTextColor()),
        link_text: c(NSColor::linkColor()),
        mark: c(NSColor::findHighlightColor()),
        mark_text: Some(Color::rgb(0, 0, 0)),
        selected_item: c(NSColor::selectedContentBackgroundColor()),
        selected_item_text: c(NSColor::alternateSelectedControlTextColor()),
        visited_text: c(NSColor::systemPurpleColor()),
        window: c(NSColor::windowBackgroundColor()),
        focus_ring: c(NSColor::keyboardFocusIndicatorColor()),
    }
}

/// `color` in sRGB, 8 bits a channel; `None` if it has no RGB form (a
/// pattern).
fn srgb(color: &NSColor) -> Option<Color> {
    let c = color.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    let b = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some(Color {
        r: b(c.redComponent()),
        g: b(c.greenComponent()),
        b: b(c.blueComponent()),
        a: b(c.alphaComponent()),
    })
}

/// The settings as last read: once, on first use; again when they change
/// ([`refresh`]).
pub(crate) fn current(mtm: MainThreadMarker) -> Settings {
    CURRENT.with(|c| {
        c.get().unwrap_or_else(|| {
            let s = Settings::read(mtm);
            c.set(Some(s));
            s
        })
    })
}

/// Read the settings again; whether they changed.
fn refresh(mtm: MainThreadMarker) -> bool {
    let now = Settings::read(mtm);
    let settings = CURRENT.with(|c| c.replace(Some(now)) != Some(now));
    let colors = Rc::new(read_colors());
    let recolored = COLORS.with(|c| {
        let old = c.replace(Some(colors.clone()));
        old.is_none_or(|o| *o != *colors)
    });
    settings | recolored
}

/// Apply `s` to `doc`: the caret blink, the smooth wheel and reduced
/// motion, the dark scheme - unless the window fixes it (`fixed_dark`:
/// `<title type=system-light>` / `-dark`, ADR-0247). Whether a repaint is
/// due.
pub(crate) fn apply(doc: &mut Document, s: Settings, fixed_dark: Option<bool>) -> bool {
    doc.set_smooth_wheel(s.animates);
    let colors = colors();
    // `|`, not `||`: every setting is applied
    doc.set_system_colors(&colors.0, &colors.1)
        | doc.set_system_caret_blink(s.caret_blink)
        | doc.set_reduced_motion(!s.animates)
        | doc.set_dark_mode(fixed_dark.unwrap_or(s.dark))
}

/// The dark scheme a title bar mode fixes: `type=system-light` / `-dark`.
pub(crate) fn fixed_dark(mode: Option<rwg_engine::TitleChromeMode>) -> Option<bool> {
    match mode {
        Some(rwg_engine::TitleChromeMode::System(rwg_engine::ThemePreference::Light)) => {
            Some(false)
        }
        Some(rwg_engine::TitleChromeMode::System(rwg_engine::ThemePreference::Dark)) => Some(true),
        _ => None,
    }
}

/// Call `changed` whenever the settings change: the appearance switching
/// between light and dark, the accessibility display options. Once per
/// process; the observers live as long as it.
pub(crate) fn watch(mtm: MainThreadMarker, changed: fn()) {
    let block = RcBlock::new(move |_: NonNull<NSNotification>| {
        if refresh(mtm) {
            changed();
        }
    });
    let main = NSOperationQueue::mainQueue();
    // SAFETY: the blocks run on the main queue, this thread; the observer
    // tokens are kept for the process's life (leaked on purpose)
    unsafe {
        let theme = NSString::from_str("AppleInterfaceThemeChangedNotification");
        let token = NSDistributedNotificationCenter::defaultCenter()
            .addObserverForName_object_queue_usingBlock(Some(&theme), None, Some(&main), &block);
        std::mem::forget(token);
        // the accent or highlight colour (ADR-0257)
        let token = objc2_foundation::NSNotificationCenter::defaultCenter()
            .addObserverForName_object_queue_usingBlock(
                Some(objc2_app_kit::NSSystemColorsDidChangeNotification),
                None,
                Some(&main),
                &block,
            );
        std::mem::forget(token);
        let token = NSWorkspace::sharedWorkspace()
            .notificationCenter()
            .addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                None,
                Some(&main),
                &block,
            );
        std::mem::forget(token);
    }
}

/// The insertion point's blink period: `NSTextInsertionPointBlinkPeriodOn`
/// when the user set one, AppKit's own otherwise; a huge one means it
/// doesn't blink.
fn caret_blink() -> Option<Duration> {
    let key = NSString::from_str("NSTextInsertionPointBlinkPeriodOn");
    let defaults = NSUserDefaults::standardUserDefaults();
    let ms = if defaults.objectForKey(&key).is_some() {
        defaults.integerForKey(&key)
    } else {
        DEFAULT_BLINK_MS
    };
    (ms > 0 && ms < 60_000).then(|| Duration::from_millis(ms as u64))
}

/// Whether the app's (the system's) appearance is a dark one.
fn dark(mtm: MainThreadMarker) -> bool {
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: constants AppKit exports
    let (aqua, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    app.effectiveAppearance()
        .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[aqua, dark]))
        .is_some_and(|m| &*m == dark)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each setting that changes asks for a repaint; the same again
    /// asks for none.
    #[test]
    fn apply_hands_the_settings_to_a_document() {
        let mut doc = Document::new();
        doc.load_html("<p>x</p>");
        let light = Settings {
            caret_blink: Some(Duration::from_millis(560)),
            animates: true,
            dark: false,
        };
        apply(&mut doc, light, None);
        assert!(!apply(&mut doc, light, None), "nothing changed");
        let still = Settings {
            animates: false,
            ..light
        };
        assert!(apply(&mut doc, still, None), "reduced motion");
        let dark = Settings {
            dark: true,
            ..still
        };
        assert!(apply(&mut doc, dark, None), "dark");
        assert!(doc.dark_mode());
        assert!(
            apply(&mut doc, dark, Some(false)),
            "a fixed light title bar"
        );
        assert!(!doc.dark_mode());
        assert_eq!(
            fixed_dark(Some(rwg_engine::TitleChromeMode::System(
                rwg_engine::ThemePreference::Dark
            ))),
            Some(true)
        );
        assert_eq!(fixed_dark(Some(rwg_engine::TitleChromeMode::Custom)), None);
    }

    /// `<title type=system-light>` / `-dark` fix the scheme; the other
    /// title bars follow the system's.
    #[test]
    fn a_title_bar_mode_may_fix_the_scheme() {
        use rwg_engine::{ThemePreference, TitleChromeMode};
        let sys = |t| fixed_dark(Some(TitleChromeMode::System(t)));
        assert_eq!(sys(ThemePreference::Light), Some(false));
        assert_eq!(sys(ThemePreference::Dark), Some(true));
        assert_eq!(sys(ThemePreference::Auto), None);
        assert_eq!(fixed_dark(None), None);
    }

    #[test]
    fn the_blink_is_a_plausible_period() {
        if let Some(b) = caret_blink() {
            assert!(b >= Duration::from_millis(50) && b < Duration::from_secs(60));
        }
    }

    /// AppKit's colours come for both appearances: an accent in each, a
    /// dark canvas under the dark one (ADR-0257).
    #[test]
    fn the_system_colors_are_read_per_appearance() {
        let (light, dark) = read_colors();
        assert!(light.accent_color.is_some() && dark.accent_color.is_some());
        let lum = |c: Option<Color>| c.map_or(0, |c| c.r as u32 + c.g as u32 + c.b as u32);
        assert!(lum(light.canvas) > lum(dark.canvas), "{light:?} / {dark:?}");
        assert!(lum(light.window) > lum(dark.window));
    }
}
