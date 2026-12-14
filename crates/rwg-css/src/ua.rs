//! The engine's built-in (user-agent) stylesheet: the structure every
//! platform shares (`ua/base.css`) and the platform's theme
//! (`ua/win.css`, `ua/mac.css`), ADR-0256. A build has its platform's
//! theme only; the feature `ua-themes` builds in both ([`Theme`]).
//!
//! The shared base supplies structural `display`, sane text defaults and
//! form-control baselines. Platform themes add appearance and interaction
//! states using ordinary CSS, without a preprocessing stage (ADR-0006).

#[cfg(feature = "table")]
macro_rules! table_css {
    () => {
        include_str!("ua/table.css")
    };
}
#[cfg(not(feature = "table"))]
macro_rules! table_css {
    () => {
        ""
    };
}
#[cfg(feature = "tree")]
macro_rules! tree_css {
    () => {
        include_str!("ua/tree.css")
    };
}
#[cfg(feature = "vtree")]
macro_rules! vtree_css {
    () => {
        include_str!("ua/vtree.css")
    };
}
#[cfg(not(feature = "vtree"))]
macro_rules! vtree_css {
    () => {
        ""
    };
}
#[cfg(not(feature = "tree"))]
macro_rules! tree_css {
    () => {
        ""
    };
}

/// A UA theme (ADR-0256): how the controls, the selection, dialogs,
/// dropdowns and tips look. A build has its platform's
/// ([`Theme::NATIVE`]); the feature `ua-themes` builds in every one, for
/// an app that picks another (`Document::set_ua_theme`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Theme {
    /// Windows 11's controls
    Windows,
    /// macOS's (AppKit's) controls
    Mac,
}

impl Theme {
    /// This platform's theme: macOS's on a Mac, Windows' elsewhere.
    pub const NATIVE: Theme = if cfg!(target_os = "macos") {
        Theme::Mac
    } else {
        Theme::Windows
    };

    /// Whether this build has the theme: its platform's always, any with
    /// the feature `ua-themes`. One it lacks is [`Theme::NATIVE`] instead.
    pub const fn available(self) -> bool {
        cfg!(feature = "ua-themes") || self as u8 == Self::NATIVE as u8
    }

    /// The theme's light and dark sheets' sources.
    fn sources(self) -> (&'static str, &'static str) {
        match self {
            #[cfg(any(feature = "ua-themes", not(target_os = "macos")))]
            Theme::Windows => (include_str!("ua/win.css"), include_str!("ua/win-dark.css")),
            #[cfg(any(feature = "ua-themes", target_os = "macos"))]
            Theme::Mac => (include_str!("ua/mac.css"), include_str!("ua/mac-dark.css")),
            #[allow(unreachable_patterns)]
            _ => Self::NATIVE.sources(),
        }
    }

    fn index(self, dark: bool) -> usize {
        self as usize * 2 + dark as usize
    }
}

thread_local! {
    /// each theme's light and dark sheet, parsed on first use
    static SHEETS: std::cell::RefCell<[Option<std::rc::Rc<crate::parser::Stylesheet>>; 4]> =
        const { std::cell::RefCell::new([None, None, None, None]) };
}

/// The structure, then `theme`'s sheet, and with the `rtl` feature
/// [`UA_RTL_CSS`] after it.
fn ua_source(theme: Theme) -> String {
    let (light, _) = theme.sources();
    let mut s = String::with_capacity(BASE_CSS.len() + light.len() + 512);
    s.push_str(BASE_CSS);
    s.push_str(light);
    #[cfg(feature = "rtl")]
    s.push_str(UA_RTL_CSS);
    s
}

fn sheet(theme: Theme, dark: bool) -> std::rc::Rc<crate::parser::Stylesheet> {
    SHEETS.with(|s| {
        s.borrow_mut()[theme.index(dark)]
            .get_or_insert_with(|| {
                std::rc::Rc::new(crate::parser::Stylesheet::parse(&if dark {
                    theme.sources().1.to_string()
                } else {
                    ua_source(theme)
                }))
            })
            .clone()
    })
}

/// [`UA_CSS`], parsed once per thread and shared by every stylist that
/// starts from it ([`crate::cascade::Stylist::with_ua`]) - a document used to
/// parse it again on every load (ADR-0076).
pub fn shared_sheet() -> std::rc::Rc<crate::parser::Stylesheet> {
    sheet(Theme::NATIVE, false)
}

/// [`UA_DARK_CSS`], parsed once per thread (ADR-0200).
pub fn shared_dark_sheet() -> std::rc::Rc<crate::parser::Stylesheet> {
    sheet(Theme::NATIVE, true)
}

/// `theme`'s UA sheet (the structure, then the theme), parsed once per
/// thread; [`Theme::NATIVE`]'s if this build lacks it.
pub fn shared_sheet_for(theme: Theme) -> std::rc::Rc<crate::parser::Stylesheet> {
    sheet(theme, false)
}

/// `theme`'s dark sheet, parsed once per thread.
pub fn shared_dark_sheet_for(theme: Theme) -> std::rc::Rc<crate::parser::Stylesheet> {
    sheet(theme, true)
}

/// The UA sheet's structure, the same on every platform (ADR-0256): what
/// is a block, lists, headings, the behaviors, inert content, panes,
/// tables. Written with CSS nesting (ADR-0053).
pub const BASE_CSS: &str = concat!(
    include_str!("ua/base.css"),
    table_css!(),
    tree_css!(),
    vtree_css!()
);

/// The native theme: how the controls look, after [`BASE_CSS`]
/// (ADR-0256).
#[cfg(not(target_os = "macos"))]
pub const THEME_CSS: &str = include_str!("ua/win.css");
/// The native theme: how the controls look, after [`BASE_CSS`]
/// (ADR-0256).
#[cfg(target_os = "macos")]
pub const THEME_CSS: &str = include_str!("ua/mac.css");

/// The UA stylesheet: [`BASE_CSS`] then [`THEME_CSS`]. [`shared_sheet`] is
/// it parsed.
#[cfg(all(not(target_os = "macos"), not(feature = "table")))]
pub const UA_CSS: &str = concat!(
    include_str!("ua/base.css"),
    tree_css!(),
    vtree_css!(),
    include_str!("ua/win.css")
);
/// The native UA stylesheet including optional table structure.
#[cfg(all(not(target_os = "macos"), feature = "table"))]
pub const UA_CSS: &str = concat!(
    include_str!("ua/base.css"),
    include_str!("ua/table.css"),
    tree_css!(),
    vtree_css!(),
    include_str!("ua/win.css")
);
/// The UA stylesheet: [`BASE_CSS`] then [`THEME_CSS`]. [`shared_sheet`] is
/// it parsed.
#[cfg(all(target_os = "macos", not(feature = "table")))]
pub const UA_CSS: &str = concat!(
    include_str!("ua/base.css"),
    tree_css!(),
    vtree_css!(),
    include_str!("ua/mac.css")
);
/// The native UA stylesheet including optional table structure.
#[cfg(all(target_os = "macos", feature = "table"))]
pub const UA_CSS: &str = concat!(
    include_str!("ua/base.css"),
    include_str!("ua/table.css"),
    tree_css!(),
    vtree_css!(),
    include_str!("ua/mac.css")
);

/// The UA rules for right-to-left text (ADR-0202), after [`UA_CSS`] with
/// the `rtl` feature: `dir` sets an element's direction and isolates its
/// text from its neighbours'; `<bdi>` isolates, `<bdo>` overrides.
#[cfg(feature = "rtl")]
pub const UA_RTL_CSS: &str = include_str!("ua/rtl.css");

/// The native theme's dark sheet (ADR-0200), [`shared_dark_sheet`]
/// parsed: the engine adds it after [`UA_CSS`] while `<html>` is `:dark` -
/// the page takes a dark scheme (`:root { color-scheme: light dark }`) and
/// the system is dark - and leaves it out otherwise, so a light page pays
/// nothing for it. Its selectors are the light ones', so each rule
/// overrides exactly its own light counterpart; a light rule more specific
/// than any dark one (a container checkbox's transparent background) keeps
/// holding.
#[cfg(not(target_os = "macos"))]
pub const UA_DARK_CSS: &str = include_str!("ua/win-dark.css");
/// The native theme's dark sheet (ADR-0200): see the other platforms'.
#[cfg(target_os = "macos")]
pub const UA_DARK_CSS: &str = include_str!("ua/mac-dark.css");

/// The native theme's system colours (ADR-0257), light or dark: what
/// `sys-color()` and `AccentColor`, `Highlight`, ... give where the host
/// gave none.
pub fn default_system_colors(dark: bool) -> crate::system_colors::SystemColors {
    default_system_colors_for(Theme::NATIVE, dark)
}

/// `theme`'s system colours, light or dark.
pub fn default_system_colors_for(theme: Theme, dark: bool) -> crate::system_colors::SystemColors {
    match theme {
        Theme::Windows => windows_colors(dark),
        Theme::Mac => mac_colors(dark),
    }
}

/// `0xRRGGBB` as a colour.
fn hex(v: u32) -> Option<rwg_value::Color> {
    Some(rwg_value::Color::rgb(
        (v >> 16) as u8,
        (v >> 8) as u8,
        v as u8,
    ))
}

/// `0xRRGGBBAA` as a colour.
fn hexa(v: u32) -> Option<rwg_value::Color> {
    Some(rwg_value::Color {
        r: (v >> 24) as u8,
        g: (v >> 16) as u8,
        b: (v >> 8) as u8,
        a: v as u8,
    })
}

/// AppKit's colours with the blue accent (`NSColor`, sRGB), for a host
/// that gives none.
fn mac_colors(dark: bool) -> crate::system_colors::SystemColors {
    let light = crate::system_colors::SystemColors {
        accent_color: hex(0x007aff),
        accent_color_text: hex(0xffffff),
        active_text: hex(0x0068da),
        button_border: hexa(0x0000001a),
        button_face: hex(0xffffff),
        button_text: hexa(0x000000d8),
        canvas: hex(0xffffff),
        canvas_text: hex(0x000000),
        field: hex(0xffffff),
        field_text: hexa(0x000000d8),
        gray_text: hexa(0x0000003f),
        highlight: hex(0xb3d7ff),
        highlight_text: hex(0x000000),
        link_text: hex(0x0068da),
        mark: hex(0xffff00),
        mark_text: hex(0x000000),
        selected_item: hex(0x0064e1),
        selected_item_text: hex(0xffffff),
        visited_text: hex(0xaf52de),
        window: hex(0xececec),
        focus_ring: hexa(0x0067f47f),
    };
    if !dark {
        return light;
    }
    crate::system_colors::SystemColors {
        active_text: hex(0x419cff),
        button_border: hexa(0xffffff1a),
        button_face: hexa(0xffffff40),
        button_text: hexa(0xffffffd8),
        canvas: hex(0x1e1e1e),
        canvas_text: hex(0xffffff),
        field: hex(0x1e1e1e),
        field_text: hexa(0xffffffd8),
        gray_text: hexa(0xffffff3f),
        highlight: hex(0x3f638b),
        highlight_text: hex(0xffffff),
        link_text: hex(0x419cff),
        selected_item: hex(0x0059d1),
        visited_text: hex(0xbf5af2),
        window: hex(0x323232),
        focus_ring: hexa(0x1aa9ff7f),
        ..light
    }
}

/// The Windows theme's own colours.
fn windows_colors(dark: bool) -> crate::system_colors::SystemColors {
    let c = hex;
    let light = crate::system_colors::SystemColors {
        accent_color: c(0x0a58ca),
        accent_color_text: c(0xffffff),
        active_text: c(0xff0000),
        button_border: c(0x8f8f9d),
        button_face: c(0xe9e9ed),
        button_text: c(0x1a1a1a),
        canvas: c(0xffffff),
        canvas_text: c(0x1a1a1a),
        field: c(0xffffff),
        field_text: c(0x1a1a1a),
        gray_text: c(0x7f7f7f),
        highlight: c(0x0a58ca),
        highlight_text: c(0xffffff),
        link_text: c(0x0a58ca),
        mark: c(0xffff00),
        mark_text: c(0x000000),
        selected_item: c(0x0a58ca),
        selected_item_text: c(0xffffff),
        visited_text: c(0x551a8b),
        window: c(0xffffff),
        focus_ring: c(0x0a58ca),
    };
    if !dark {
        return light;
    }
    crate::system_colors::SystemColors {
        accent_color: c(0x4493f8),
        button_border: c(0x6b6b6b),
        button_face: c(0x3a3a3a),
        button_text: c(0xe6e6e6),
        canvas: c(0x1e1e1e),
        canvas_text: c(0xe6e6e6),
        field: c(0x2b2b2b),
        field_text: c(0xe6e6e6),
        gray_text: c(0x7a7a7a),
        highlight: c(0x1f6feb),
        link_text: c(0x6cb6ff),
        selected_item: c(0x1f6feb),
        visited_text: c(0xb392f0),
        window: c(0x1e1e1e),
        focus_ring: c(0x4493f8),
        ..light
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Stylesheet;

    #[test]
    fn the_parsed_sheet_is_shared() {
        assert!(std::rc::Rc::ptr_eq(&shared_sheet(), &shared_sheet()));
    }

    #[test]
    fn ua_sheet_parses_cleanly() {
        let sheet = Stylesheet::parse(UA_CSS);
        // a healthy number of rules, no panics
        assert!(sheet.rules.len() > 20, "got {} rules", sheet.rules.len());
        // sanity: `div` gets display:block somewhere
        let has_div_block = sheet.rules.iter().any(|r| {
            r.selectors
                .0
                .iter()
                .any(|s| format!("{:?}", s).contains("\"div\""))
                && r.decls.iter().any(|d| {
                    matches!(
                        d.setter,
                        crate::properties::Setter::Display(crate::properties::Display::Block)
                    )
                })
        });
        assert!(has_div_block);
    }
}
