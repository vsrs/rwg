//! System colours (ADR-0257): the platform's own colours, which the host
//! knows and the user may change (macOS's accent colour) while a page is
//! open - CSS Color 4's keywords (`AccentColor`, `Highlight`, `Canvas`,
//! ...) and the function `sys-color(<name>)`.
//!
//! - **`sys-color(accentcolor)`** is a colour from the document's palette:
//!   the UA theme's defaults ([`crate::ua::default_system_colors`]) under
//!   what the host gave ([`SystemColors`]). Every stylist registers it
//!   with its own palette (`Stylist::set_system_colors`), never the
//!   standard registry the sheets are parsed with, so a declaration
//!   calling it is always deferred to the cascade and follows a palette
//!   that changed under an already parsed sheet - inside `color-mix()`
//!   too. A page that doesn't use it pays nothing.
//! - **Keywords.** In a colour-taking property (or a custom property) the
//!   parser writes a system colour keyword as that call
//!   (`AccentColor` -> `sys-color(accentcolor)`). Elsewhere
//!   (`animation-name: highlight`) the word stays a word.
//! - **Two more** names with no CSS keyword: `window` (a window's
//!   background) and `focusring` (the keyboard focus ring).

use rwg_value::names::ident;
use std::cell::RefCell;
use std::rc::Rc;

use rwg_value::{Color, Value};

use crate::functions::{
    CssEvalContext, CssEvaluator, CssExpectedType, CssExpr, CssFunction, CssFunctionCall,
    CssFunctionError,
};

/// The function's name.
pub const FUNCTION: &str = "sys-color";

/// CSS Color 4's system colour keywords, lowercased: each is
/// `sys-color(<keyword>)`.
const KEYWORDS: &[&str] = &[
    "accentcolor",
    "accentcolortext",
    "activetext",
    "buttonborder",
    "buttonface",
    "buttontext",
    ident::CANVAS,
    "canvastext",
    ident::FIELD,
    "fieldtext",
    "graytext",
    "highlight",
    "highlighttext",
    "linktext",
    ident::MARK,
    "marktext",
    "selecteditem",
    "selecteditemtext",
    "visitedtext",
];

/// The system colour `ident` names, lowercased, if it is a keyword.
pub(crate) fn keyword(ident: &str) -> Option<&'static str> {
    KEYWORDS
        .iter()
        .find(|k| k.eq_ignore_ascii_case(ident))
        .copied()
}

/// `prop` takes a colour somewhere in its value, so a system colour keyword
/// in it is one; a custom property may hold one. No allocation: it runs for
/// every declaration parsed.
pub(crate) fn takes_colors(prop: &str) -> bool {
    let starts = |p: &str| {
        prop.len() >= p.len() && prop.as_bytes()[..p.len()].eq_ignore_ascii_case(p.as_bytes())
    };
    starts("--")
        || prop
            .as_bytes()
            .windows(5)
            .any(|w| w.eq_ignore_ascii_case(b"color"))
        || [
            ident::BACKGROUND,
            "border",
            "outline",
            ident::BOX_SHADOW,
            "text-shadow",
            ident::TEXT_DECORATION,
            "fill",
            "stroke",
            "column-rule",
            "caret",
        ]
        .iter()
        .any(|p| starts(p))
}

/// A palette of system colours for one appearance (light or dark): what
/// the host gave, or a theme's defaults; `None` is a colour not given.
/// Field names follow the CSS keywords.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemColors {
    pub accent_color: Option<Color>,
    pub accent_color_text: Option<Color>,
    pub active_text: Option<Color>,
    pub button_border: Option<Color>,
    pub button_face: Option<Color>,
    pub button_text: Option<Color>,
    pub canvas: Option<Color>,
    pub canvas_text: Option<Color>,
    pub field: Option<Color>,
    pub field_text: Option<Color>,
    pub gray_text: Option<Color>,
    pub highlight: Option<Color>,
    pub highlight_text: Option<Color>,
    pub link_text: Option<Color>,
    pub mark: Option<Color>,
    pub mark_text: Option<Color>,
    pub selected_item: Option<Color>,
    pub selected_item_text: Option<Color>,
    pub visited_text: Option<Color>,
    /// a window's background (`sys-color(window)`, no CSS keyword)
    pub window: Option<Color>,
    /// the keyboard focus ring (`sys-color(focusring)`, no CSS keyword)
    pub focus_ring: Option<Color>,
}

impl SystemColors {
    /// The colour `name` names (a keyword, `window` or `focusring`, any
    /// case), if this palette has it.
    pub fn get(&self, name: &str) -> Option<Color> {
        let n = name.to_ascii_lowercase();
        match n.as_str() {
            "accentcolor" => self.accent_color,
            "accentcolortext" => self.accent_color_text,
            "activetext" => self.active_text,
            "buttonborder" => self.button_border,
            "buttonface" => self.button_face,
            "buttontext" => self.button_text,
            ident::CANVAS => self.canvas,
            "canvastext" => self.canvas_text,
            ident::FIELD => self.field,
            "fieldtext" => self.field_text,
            "graytext" => self.gray_text,
            "highlight" => self.highlight,
            "highlighttext" => self.highlight_text,
            "linktext" => self.link_text,
            ident::MARK => self.mark,
            "marktext" => self.mark_text,
            "selecteditem" => self.selected_item,
            "selecteditemtext" => self.selected_item_text,
            "visitedtext" => self.visited_text,
            ident::WINDOW => self.window,
            "focusring" => self.focus_ring,
            _ => None,
        }
    }

    /// This palette, a colour it lacks taken from `under`.
    pub fn over(&self, under: &SystemColors) -> SystemColors {
        let o = |a: Option<Color>, b: Option<Color>| a.or(b);
        SystemColors {
            accent_color: o(self.accent_color, under.accent_color),
            accent_color_text: o(self.accent_color_text, under.accent_color_text),
            active_text: o(self.active_text, under.active_text),
            button_border: o(self.button_border, under.button_border),
            button_face: o(self.button_face, under.button_face),
            button_text: o(self.button_text, under.button_text),
            canvas: o(self.canvas, under.canvas),
            canvas_text: o(self.canvas_text, under.canvas_text),
            field: o(self.field, under.field),
            field_text: o(self.field_text, under.field_text),
            gray_text: o(self.gray_text, under.gray_text),
            highlight: o(self.highlight, under.highlight),
            highlight_text: o(self.highlight_text, under.highlight_text),
            link_text: o(self.link_text, under.link_text),
            mark: o(self.mark, under.mark),
            mark_text: o(self.mark_text, under.mark_text),
            selected_item: o(self.selected_item, under.selected_item),
            selected_item_text: o(self.selected_item_text, under.selected_item_text),
            visited_text: o(self.visited_text, under.visited_text),
            window: o(self.window, under.window),
            focus_ring: o(self.focus_ring, under.focus_ring),
        }
    }
}

/// `sys-color(<name>)` over a palette the document keeps current.
pub struct SysColor(pub Rc<RefCell<SystemColors>>);

impl CssFunction for SysColor {
    fn evaluate(
        &self,
        call: &CssFunctionCall,
        _: &mut CssEvaluator<'_>,
        _: CssExpectedType,
        _: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        let [CssExpr::Ident(name)] = call.positional.as_slice() else {
            return Err(CssFunctionError::new(
                "sys-color() takes one name: sys-color(accentcolor)",
            ));
        };
        self.0
            .borrow()
            .get(name)
            .map(Value::Color)
            .ok_or_else(|| CssFunctionError::new(format!("sys-color({name}): no such colour")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_and_the_properties_that_take_them() {
        assert_eq!(keyword("AccentColor"), Some("accentcolor"));
        assert_eq!(keyword("HIGHLIGHT"), Some("highlight"));
        assert_eq!(keyword("red"), None);
        assert!(takes_colors("background-color"));
        assert!(takes_colors("Border-Top"));
        assert!(takes_colors("--accent"));
        assert!(takes_colors("scrollbar-color"));
        assert!(!takes_colors("animation-name"));
        assert!(!takes_colors("font-family"));
    }

    #[test]
    fn a_palette_over_another_fills_its_gaps() {
        let red = Color::rgb(255, 0, 0);
        let blue = Color::rgb(0, 0, 255);
        let host = SystemColors {
            accent_color: Some(red),
            ..Default::default()
        };
        let theme = SystemColors {
            accent_color: Some(blue),
            canvas: Some(blue),
            ..Default::default()
        };
        let p = host.over(&theme);
        assert_eq!(p.get("AccentColor"), Some(red));
        assert_eq!(p.get("canvas"), Some(blue));
        assert_eq!(p.get("window"), None);
        assert_eq!(p.get("nonsense"), None);
    }
}
