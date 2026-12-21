//! The CSS-wide keywords `inherit`, `initial`, `unset`, `revert`
//! (ADR-0123).
//!
//! A declaration whose whole value is one of them becomes one
//! [`Setter::Global`](crate::properties::Setter::Global) per longhand it
//! covers (a shorthand expands; `all` covers every longhand). The cascade
//! resolves each at the end of `Stylist::compute`, where the parent is
//! known: [`copy`] takes the longhand from the parent's style (`inherit`)
//! or the initial style (`initial`). `unset` is `inherit` for an inherited
//! property and `initial` for the rest; `revert` acts as `unset`, since rwg
//! keeps no per-origin cascade to roll back to.

use crate::properties::{ComputedStyle, current_color as cc};
use rwg_value::names::ident;

/// A CSS-wide keyword.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobalKeyword {
    Inherit,
    Initial,
    Unset,
    /// treated as [`GlobalKeyword::Unset`]
    Revert,
}

impl GlobalKeyword {
    pub fn parse(word: &str) -> Option<GlobalKeyword> {
        Some(match word.to_ascii_lowercase().as_str() {
            "inherit" => GlobalKeyword::Inherit,
            "initial" => GlobalKeyword::Initial,
            "unset" => GlobalKeyword::Unset,
            "revert" | "revert-layer" => GlobalKeyword::Revert,
            _ => return None,
        })
    }

    /// Whether `longhand` takes its value from the parent under this
    /// keyword (else from the initial style).
    pub fn from_parent(self, longhand: &str) -> bool {
        match self {
            GlobalKeyword::Inherit => true,
            GlobalKeyword::Initial => false,
            GlobalKeyword::Unset | GlobalKeyword::Revert => inherited(longhand),
        }
    }
}

/// Every longhand [`copy`] knows, for `all`.
const ALL: &[&str] = &[
    "display",
    ident::POSITION,
    "box-sizing",
    "top",
    "right",
    "bottom",
    "left",
    ident::WIDTH,
    ident::HEIGHT,
    "min-width",
    "min-height",
    "max-width",
    "max-height",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "border-top-width",
    "border-right-width",
    "border-bottom-width",
    "border-left-width",
    "border-top-style",
    "border-right-style",
    "border-bottom-style",
    "border-left-style",
    "border-top-color",
    "border-right-color",
    "border-bottom-color",
    "border-left-color",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-bottom-right-radius",
    "border-bottom-left-radius",
    "overflow-x",
    "overflow-y",
    "flex-direction",
    "flex-wrap",
    "flex-grow",
    "flex-shrink",
    "flex-basis",
    "justify-content",
    "align-items",
    "align-self",
    "align-content",
    "row-gap",
    "column-gap",
    "order",
    ident::COLOR,
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "line-height",
    "text-align",
    "direction",
    "unicode-bidi",
    "white-space",
    "background-color",
    "opacity",
    "visibility",
    "pointer-events",
    "z-index",
    "outline-width",
    "outline-style",
    "outline-color",
    "outline-offset",
    "container-type",
    "container-name",
    "app-region",
    ident::MATERIAL,
    #[cfg(feature = "grid")]
    "grid-template-columns",
    #[cfg(feature = "grid")]
    "grid-template-rows",
    #[cfg(feature = "grid")]
    "grid-auto-flow",
    #[cfg(feature = "grid")]
    "grid-column",
    #[cfg(feature = "grid")]
    "grid-row",
    "vertical-align",
    "behavior",
    "scrollbar-margin",
    "scrollbar-thumb-margin",
    "scrollbar-gutter",
    "scrollbar-drag",
    "transition",
    "animation",
    "scroll-behavior",
    "letter-spacing",
    "text-indent",
    "cursor",
    "scrollbar-width",
    "scrollbar-color",
    "scrollbar-reveal",
    "interpolate-size",
    "text-transform",
    "text-overflow",
    "overflow-wrap",
    "word-break",
    "tab-size",
    "tab-key",
    "list-style-type",
    "list-style-position",
    "interactivity",
    "caret-color",
    "caret-shape",
    "caret-animation",
    "caret-blink-time",
    "caret-foreground",
];

/// The longhands `name` covers: a shorthand's, `all`'s, or `name` itself.
pub fn longhands(name: &str) -> Vec<&str> {
    let s: &[&'static str] = match name {
        "all" => ALL,
        "margin" => &["margin-top", "margin-right", "margin-bottom", "margin-left"],
        "padding" => &[
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ],
        "inset" => &["top", "right", "bottom", "left"],
        "border-width" => &[
            "border-top-width",
            "border-right-width",
            "border-bottom-width",
            "border-left-width",
        ],
        "border-style" => &[
            "border-top-style",
            "border-right-style",
            "border-bottom-style",
            "border-left-style",
        ],
        "border-color" => &[
            "border-top-color",
            "border-right-color",
            "border-bottom-color",
            "border-left-color",
        ],
        "border" => &[
            "border-top-width",
            "border-right-width",
            "border-bottom-width",
            "border-left-width",
            "border-top-style",
            "border-right-style",
            "border-bottom-style",
            "border-left-style",
            "border-top-color",
            "border-right-color",
            "border-bottom-color",
            "border-left-color",
        ],
        "border-top" => &["border-top-width", "border-top-style", "border-top-color"],
        "border-right" => &[
            "border-right-width",
            "border-right-style",
            "border-right-color",
        ],
        "border-bottom" => &[
            "border-bottom-width",
            "border-bottom-style",
            "border-bottom-color",
        ],
        "border-left" => &[
            "border-left-width",
            "border-left-style",
            "border-left-color",
        ],
        "border-radius" => &[
            "border-top-left-radius",
            "border-top-right-radius",
            "border-bottom-right-radius",
            "border-bottom-left-radius",
        ],
        "outline" => &["outline-width", "outline-style", "outline-color"],
        "overflow" => &["overflow-x", "overflow-y"],
        // rwg's own shorthand (ADR-0217)
        ident::SIZE => &[ident::WIDTH, ident::HEIGHT],
        "flex" => &["flex-grow", "flex-shrink", "flex-basis"],
        "flex-flow" => &["flex-direction", "flex-wrap"],
        "gap" | "grid-gap" => &["row-gap", "column-gap"],
        "font" => &[
            "font-style",
            "font-weight",
            "font-size",
            "line-height",
            "font-family",
        ],
        ident::BACKGROUND => &[
            "background-color",
            ident::BACKGROUND_IMAGE,
            ident::BACKGROUND,
        ],
        "container" => &["container-type", "container-name"],
        "list-style" => &["list-style-type", "list-style-position"],
        n if n.starts_with("transition-") => &["transition"],
        n if n.starts_with("animation-") => &["animation"],
        n => return vec![n],
    };
    s.to_vec()
}

/// CSS's inherited longhands, of those rwg models.
pub fn inherited(longhand: &str) -> bool {
    matches!(
        longhand,
        ident::COLOR
            | "font-family"
            | "font-size"
            | "font-weight"
            | "font-style"
            | "line-height"
            | "text-align"
            | "direction"
            | "white-space"
            | "visibility"
            | "pointer-events"
            | "cursor"
            | "letter-spacing"
            | "text-indent"
            | "scrollbar-width"
            | "scrollbar-color"
            | "scrollbar-reveal"
            | "interpolate-size"
            | "text-transform"
            | "overflow-wrap"
            | "word-break"
            | "tab-size"
            | "tab-key"
            | "list-style-type"
            | "list-style-position"
            | "interactivity"
            | "caret-color"
            | "caret-shape"
            | "caret-animation"
            | "caret-blink-time"
            | "caret-foreground"
    )
}

/// Set a rare / rare-inherited field only when it changes, so the block
/// stays shared (ADR-0092).
macro_rules! copy_rare {
    ($dst:ident, $src:ident, $field:ident) => {{
        if $dst.rare().$field != $src.rare().$field {
            $dst.rare_mut().$field = $src.rare().$field.clone();
        }
    }};
}
macro_rules! copy_inh {
    ($dst:ident, $src:ident, $field:ident) => {{
        if $dst.inh().$field != $src.inh().$field {
            $dst.inh_mut().$field = $src.inh().$field.clone();
        }
    }};
}

/// Copy longhand `name` from `src` into `dst`. A name the typed style
/// doesn't model is a raw-bag property: its raw text is copied, or removed
/// when `src` has none.
pub fn copy(dst: &mut ComputedStyle, src: &ComputedStyle, name: &str) {
    // a colour carries its `currentcolor` bit with it (ADR-0116)
    let bit = |dst: &mut ComputedStyle, b: u8| {
        dst.current_color = (dst.current_color & !b) | (src.current_color & b);
    };
    match name {
        "display" => {
            dst.display = src.display;
            dst.list_item = src.list_item;
        }
        ident::POSITION => dst.position = src.position,
        "box-sizing" => dst.box_sizing = src.box_sizing,
        "top" => dst.inset.top = src.inset.top,
        "right" => dst.inset.right = src.inset.right,
        "bottom" => dst.inset.bottom = src.inset.bottom,
        "left" => dst.inset.left = src.inset.left,
        ident::WIDTH => dst.width = src.width,
        ident::HEIGHT => dst.height = src.height,
        "min-width" => dst.min_width = src.min_width,
        "min-height" => dst.min_height = src.min_height,
        "max-width" => dst.max_width = src.max_width,
        "max-height" => dst.max_height = src.max_height,
        "margin-top" => dst.margin.top = src.margin.top,
        "margin-right" => dst.margin.right = src.margin.right,
        "margin-bottom" => dst.margin.bottom = src.margin.bottom,
        "margin-left" => dst.margin.left = src.margin.left,
        "padding-top" => dst.padding.top = src.padding.top,
        "padding-right" => dst.padding.right = src.padding.right,
        "padding-bottom" => dst.padding.bottom = src.padding.bottom,
        "padding-left" => dst.padding.left = src.padding.left,
        "border-top-width" => dst.border_width.top = src.border_width.top,
        "border-right-width" => dst.border_width.right = src.border_width.right,
        "border-bottom-width" => dst.border_width.bottom = src.border_width.bottom,
        "border-left-width" => dst.border_width.left = src.border_width.left,
        "border-top-style" => dst.border_style.top = src.border_style.top,
        "border-right-style" => dst.border_style.right = src.border_style.right,
        "border-bottom-style" => dst.border_style.bottom = src.border_style.bottom,
        "border-left-style" => dst.border_style.left = src.border_style.left,
        "border-top-color" => {
            dst.border_color.top = src.border_color.top;
            bit(dst, cc::BORDER_TOP);
        }
        "border-right-color" => {
            dst.border_color.right = src.border_color.right;
            bit(dst, cc::BORDER_RIGHT);
        }
        "border-bottom-color" => {
            dst.border_color.bottom = src.border_color.bottom;
            bit(dst, cc::BORDER_BOTTOM);
        }
        "border-left-color" => {
            dst.border_color.left = src.border_color.left;
            bit(dst, cc::BORDER_LEFT);
        }
        "border-top-left-radius" => corner(dst, src, 0),
        "border-top-right-radius" => corner(dst, src, 1),
        "border-bottom-right-radius" => corner(dst, src, 2),
        "border-bottom-left-radius" => corner(dst, src, 3),
        "overflow-x" => dst.overflow_x = src.overflow_x,
        "overflow-y" => dst.overflow_y = src.overflow_y,
        "flex-direction" => dst.flex_direction = src.flex_direction,
        "flex-wrap" => dst.flex_wrap = src.flex_wrap,
        "flex-grow" => dst.flex_grow = src.flex_grow,
        "flex-shrink" => dst.flex_shrink = src.flex_shrink,
        "flex-basis" => dst.flex_basis = src.flex_basis,
        "justify-content" => dst.justify_content = src.justify_content,
        "align-items" => dst.align_items = src.align_items,
        "align-self" => dst.align_self = src.align_self,
        "align-content" => dst.align_content = src.align_content,
        "row-gap" => dst.row_gap = src.row_gap,
        "column-gap" => dst.column_gap = src.column_gap,
        "order" => dst.order = src.order,
        ident::COLOR => {
            dst.color = src.color;
            dst.current_color &= !cc::TEXT;
        }
        "font-family" => dst.font_family = src.font_family.clone(),
        "font-size" => dst.font_size = src.font_size,
        "font-weight" => dst.font_weight = src.font_weight,
        "font-style" => dst.font_style = src.font_style,
        "line-height" => dst.line_height = src.line_height,
        "text-align" => dst.text_align = src.text_align,
        "direction" => dst.direction = src.direction,
        "unicode-bidi" => dst.rare_mut().unicode_bidi = src.rare().unicode_bidi,
        "white-space" => dst.white_space = src.white_space,
        "background-color" => {
            dst.background_color = src.background_color;
            bit(dst, cc::BACKGROUND);
        }
        "opacity" => dst.opacity = src.opacity,
        "visibility" => dst.visibility = src.visibility,
        "pointer-events" => dst.pointer_events = src.pointer_events,
        "z-index" => copy_rare!(dst, src, z_index),
        "outline-width" => copy_rare!(dst, src, outline_width),
        "outline-style" => copy_rare!(dst, src, outline_style),
        "outline-color" => {
            copy_rare!(dst, src, outline_color);
            bit(dst, cc::OUTLINE);
        }
        "outline-offset" => copy_rare!(dst, src, outline_offset),
        "container-type" => copy_rare!(dst, src, container_type),
        "container-name" => copy_rare!(dst, src, container_name),
        "app-region" => copy_rare!(dst, src, app_region),
        ident::MATERIAL => copy_rare!(dst, src, material),
        #[cfg(feature = "grid")]
        "grid-template-columns"
        | "grid-template-rows"
        | "grid-auto-flow"
        | "grid-column"
        | "grid-row" => {
            let from = src.rare().grid.as_deref().cloned().unwrap_or_default();
            let g = dst.grid_mut();
            match name {
                "grid-template-columns" => g.template_columns = from.template_columns,
                "grid-template-rows" => g.template_rows = from.template_rows,
                "grid-auto-flow" => g.auto_flow = from.auto_flow,
                "grid-column" => g.column = from.column,
                _ => g.row = from.row,
            }
        }
        "vertical-align" => copy_rare!(dst, src, vertical_align),
        "behavior" => copy_rare!(dst, src, behavior),
        "scrollbar-margin" => copy_rare!(dst, src, scrollbar_margin),
        "scrollbar-thumb-margin" => copy_rare!(dst, src, scrollbar_thumb_margin),
        "scrollbar-gutter" => copy_rare!(dst, src, scrollbar_gutter),
        "scrollbar-drag" => copy_rare!(dst, src, scrollbar_drag),
        "transition" => copy_rare!(dst, src, transition),
        "animation" => copy_rare!(dst, src, animation),
        "scroll-behavior" => copy_rare!(dst, src, scroll_smooth),
        "letter-spacing" => copy_inh!(dst, src, letter_spacing),
        "text-indent" => copy_inh!(dst, src, text_indent),
        "cursor" => copy_inh!(dst, src, cursor),
        "scrollbar-width" => copy_inh!(dst, src, scrollbar_width),
        "scrollbar-color" => copy_inh!(dst, src, scrollbar_color),
        "scrollbar-reveal" => copy_inh!(dst, src, scrollbar_reveal),
        "interpolate-size" => copy_inh!(dst, src, interpolate_size),
        "text-transform" => copy_inh!(dst, src, text_transform),
        "text-overflow" => copy_rare!(dst, src, text_overflow),
        "overflow-wrap" => copy_inh!(dst, src, overflow_wrap),
        "word-break" => copy_inh!(dst, src, word_break),
        "tab-size" => copy_inh!(dst, src, tab_size),
        "tab-key" => copy_inh!(dst, src, tab_key),
        "list-style-type" => copy_inh!(dst, src, list_style_type),
        "list-style-position" => copy_inh!(dst, src, list_style_position),
        "interactivity" => copy_inh!(dst, src, interactivity),
        "caret-color" => copy_inh!(dst, src, caret_color),
        "caret-shape" => copy_inh!(dst, src, caret_shape),
        "caret-animation" => copy_inh!(dst, src, caret_animation),
        "caret-blink-time" => copy_inh!(dst, src, caret_blink_time),
        "caret-foreground" => copy_inh!(dst, src, caret_foreground),
        // a raw-bag property (`transform`, `box-shadow`, ...)
        raw => {
            let v = src.raw_get(raw).map(str::to_string);
            let have = dst.raw_get(raw).map(str::to_string);
            if v != have {
                let bag = &mut dst.rare_mut().raw;
                bag.retain(|(k, _)| k != raw);
                if let Some(v) = v {
                    bag.push((raw.to_string(), v));
                }
            }
        }
    }
}

/// One corner of `border-radius`, its px and `%` parts, and the flag that
/// lets paint skip the rare block (ADR-0115).
fn corner(dst: &mut ComputedStyle, src: &ComputedStyle, i: usize) {
    let (s, d) = (src.border_radius, &mut dst.border_radius);
    match i {
        0 => d.tl = s.tl,
        1 => d.tr = s.tr,
        2 => d.br = s.br,
        _ => d.bl = s.bl,
    }
    let pct = src.rare().border_radius_pct[i];
    if dst.rare().border_radius_pct[i] != pct {
        dst.rare_mut().border_radius_pct[i] = pct;
    }
    dst.radius_pct = dst.rare().border_radius_pct != [0.0; 4];
}
