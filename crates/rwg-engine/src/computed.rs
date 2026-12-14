//! `getComputedStyle` (ADR-0163): one property of an element's computed
//! style as CSS text, the way a browser reports it.
//!
//! - **Used values from layout** for `width` / `height` (the content box,
//!   or the border box under `box-sizing: border-box`) and for the margins,
//!   paddings and border widths: px, as browsers resolve them.
//! - **Every animatable property** through its typed reading
//!   ([`AnimProp::get`]): colours as `rgb()` / `rgba()`, lengths in px
//!   (`em` resolved), `transform` and `box-shadow` as their function lists.
//! - **Keyword properties** by name.
//! - Custom properties (`--x`) and the raw bag, as written.
//!
//! Anything else is `None`: the script gets `""`.

use rwg_css::properties::ComputedStyle;
use rwg_css::values::LengthValue;
use rwg_layout::BoxLayout;
use rwg_value::Color;
use rwg_value::names::ident;

use crate::animation::{AnimProp, AnimValue};

/// `name`'s value for an element with style `cs` and, once laid out, box
/// `layout`.
pub(crate) fn value(cs: &ComputedStyle, layout: Option<&BoxLayout>, name: &str) -> Option<String> {
    if name.starts_with("--") {
        return cs.custom.get(name).map(|v| v.trim().to_string());
    }
    if let Some(b) = layout
        && let Some(px) = used(cs, b, name)
    {
        return Some(px_css(px));
    }
    // a corner's radius: its part of the `border-radius` reading
    let corner = match name {
        "border-top-left-radius" => Some(0),
        "border-top-right-radius" => Some(1),
        "border-bottom-right-radius" => Some(2),
        "border-bottom-left-radius" => Some(3),
        _ => None,
    };
    if let Some(i) = corner
        && let AnimValue::Radii(r) = AnimProp::BorderRadius.get(cs)
    {
        return Some(corner_css(r[i], r[i + 4]));
    }
    if let Some(&p) = AnimProp::ALL.iter().find(|p| p.names()[0] == name) {
        return Some(match p.get(cs) {
            // lengths the typed reading keeps as a bare px number
            AnimValue::Number(n) if px_number(p) => px_css(n),
            v => anim_css(&v),
        });
    }
    let keyword = match name {
        "display" => kebab(&cs.display),
        ident::POSITION => kebab(&cs.position),
        "box-sizing" => kebab(&cs.box_sizing),
        "overflow-x" => kebab(&cs.overflow_x),
        "overflow-y" => kebab(&cs.overflow_y),
        "overflow" if cs.overflow_x == cs.overflow_y => kebab(&cs.overflow_x),
        "overflow" => format!("{} {}", kebab(&cs.overflow_x), kebab(&cs.overflow_y)),
        "flex-direction" => kebab(&cs.flex_direction),
        // `NoWrap` is CSS's `nowrap`
        "flex-wrap" => kebab(&cs.flex_wrap).replace("no-wrap", "nowrap"),
        "justify-content" => kebab(&cs.justify_content),
        "align-items" => kebab(&cs.align_items),
        "align-self" => kebab(&cs.align_self),
        "align-content" => kebab(&cs.align_content),
        "order" => cs.order.to_string(),
        "font-family" => cs.font_family.to_string(),
        "font-style" => kebab(&cs.font_style),
        "text-align" => kebab(&cs.text_align),
        "direction" => kebab(&cs.direction),
        "unicode-bidi" => kebab(&cs.rare().unicode_bidi),
        "white-space" => kebab(&cs.white_space),
        "pointer-events" => kebab(&cs.pointer_events),
        "z-index" => cs
            .rare()
            .z_index
            .map_or_else(|| "auto".to_string(), |z| z.to_string()),
        _ => return cs.raw_get(name).map(str::to_string),
    };
    Some(keyword)
}

/// A used value layout knows, in px.
fn used(cs: &ComputedStyle, b: &BoxLayout, name: &str) -> Option<f32> {
    Some(match name {
        ident::WIDTH if cs.box_sizing == rwg_css::properties::BoxSizing::BorderBox => {
            b.border_box.w
        }
        ident::HEIGHT if cs.box_sizing == rwg_css::properties::BoxSizing::BorderBox => {
            b.border_box.h
        }
        ident::WIDTH => b.content_box.w,
        ident::HEIGHT => b.content_box.h,
        "margin-top" => b.margin.top,
        "margin-right" => b.margin.right,
        "margin-bottom" => b.margin.bottom,
        "margin-left" => b.margin.left,
        "padding-top" => b.padding.top,
        "padding-right" => b.padding.right,
        "padding-bottom" => b.padding.bottom,
        "padding-left" => b.padding.left,
        "border-top-width" => b.border.top,
        "border-right-width" => b.border.right,
        "border-bottom-width" => b.border.bottom,
        "border-left-width" => b.border.left,
        _ => return None,
    })
}

/// Whether `p`'s typed value is a number of px.
fn px_number(p: AnimProp) -> bool {
    use AnimProp::*;
    matches!(
        p,
        OutlineWidth
            | OutlineOffset
            | BorderTopWidth
            | BorderRightWidth
            | BorderBottomWidth
            | BorderLeftWidth
            | FontSize
            | LetterSpacing
            | TextIndent
    )
}

/// A unit-variant keyword enum's CSS name: its variant in kebab case
/// (`InlineBlock` -> `inline-block`).
fn kebab(v: &impl std::fmt::Debug) -> String {
    rwg_value::names::kebab_case(&format!("{v:?}")).into_owned()
}

fn px_css(px: f32) -> String {
    format!("{}px", round(px))
}

/// A number as CSS prints it: no trailing zeros, at most 3 decimals.
fn round(n: f32) -> f32 {
    (n * 1000.0).round() / 1000.0
}

fn color_css(c: Color) -> String {
    if c.a == 255 {
        format!("rgb({}, {}, {})", c.r, c.g, c.b)
    } else {
        format!(
            "rgba({}, {}, {}, {})",
            c.r,
            c.g,
            c.b,
            round(c.a as f32 / 255.0)
        )
    }
}

fn length_css(l: LengthValue) -> String {
    use LengthValue as L;
    let unit = |v: f32, u: &str| format!("{}{u}", round(v));
    match l {
        L::Auto => "auto".to_string(),
        L::Dip(v) => unit(v, "px"),
        L::Percent(v) => unit(v, "%"),
        L::Em(v) => unit(v, ident::EM),
        L::Rem(v) => unit(v, "rem"),
        L::Vw(v) => unit(v, "vw"),
        L::Vh(v) => unit(v, "vh"),
        L::Vmin(v) => unit(v, "vmin"),
        L::Vmax(v) => unit(v, "vmax"),
        L::Cqw(v) => unit(v, "cqw"),
        L::Cqh(v) => unit(v, "cqh"),
        L::Cqi(v) => unit(v, "cqi"),
        L::Cqb(v) => unit(v, "cqb"),
        L::Cqmin(v) => unit(v, "cqmin"),
        L::Cqmax(v) => unit(v, "cqmax"),
        L::Calc { px, centipercent } => format!(
            "calc({}% + {}px)",
            round(centipercent as f32 / 100.0),
            round(px)
        ),
        // a `min()` / `max()` only layout resolves
        L::Expr(_) => String::new(),
        L::MinContent => "min-content".to_string(),
        L::MaxContent => "max-content".to_string(),
        L::FitContent => "fit-content".to_string(),
    }
}

/// One corner's radius: px, a percentage, or both.
fn corner_css(px: f32, pct: f32) -> String {
    match (px, pct) {
        (px, 0.0) => px_css(px),
        (0.0, pct) => format!("{}%", round(pct)),
        (px, pct) => format!("calc({}% + {})", round(pct), px_css(px)),
    }
}

fn anim_css(v: &AnimValue) -> String {
    match v {
        AnimValue::Number(n) => round(*n).to_string(),
        AnimValue::Color(c) => color_css(*c),
        AnimValue::ColorPair(a, b) => format!("{} {}", color_css(*a), color_css(*b)),
        AnimValue::Transform(t) if t.is_empty() => ident::NONE.to_string(),
        AnimValue::Transform(t) => rwg_css::transform::to_css(t),
        AnimValue::Shadows(s) if s.is_empty() => ident::NONE.to_string(),
        AnimValue::Shadows(s) => rwg_css::shadow::to_css(s),
        AnimValue::Raw(s) => s.to_string(),
        AnimValue::Length(l) => length_css(*l),
        AnimValue::Radii(r) => (0..4)
            .map(|i| corner_css(r[i], r[i + 4]))
            .collect::<Vec<_>>()
            .join(" "),
        AnimValue::LineHeight(rwg_css::properties::LineHeight::Normal) => "normal".to_string(),
        AnimValue::LineHeight(rwg_css::properties::LineHeight::Number(n)) => round(*n).to_string(),
        AnimValue::LineHeight(rwg_css::properties::LineHeight::Length(l)) => length_css(*l),
        AnimValue::Visibility(v) => kebab(v),
        AnimValue::Display(d) => kebab(d),
    }
}

#[cfg(test)]
mod tests {
    use crate::Document;
    use rwg_geom::Size;

    /// Each kind of value as CSS text (ADR-0163): lengths in their units,
    /// `calc()`, colour pairs, function lists, radii, line heights,
    /// keywords, used sizes and the raw bag.
    #[test]
    fn values_read_back_as_css_text() {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(400.0, 300.0));
        doc.load_html(
            "<style>body{margin:0} #x{min-width:50%;max-width:10em;min-height:3vh;\
             top:2rem;left:auto;flex-basis:calc(50% + 10px);height:20px;font-size:10px;\
             scrollbar-color:#ff0000 #0000ff;transform:rotate(10deg);\
             box-shadow:1px 2px 3px #000000;border-radius:5px 10% 0 0;line-height:normal;\
             visibility:hidden;overflow:hidden auto;user-select:none;outline-width:2px}\
             #y{line-height:1.5} #z{line-height:20px;display:inline-block}</style>\
             <div id=x></div><div id=y></div><span id=z></span>",
        );
        doc.pump(&mut crate::CrudeText);
        let v = |doc: &Document, sel: &str, p: &str| {
            doc.computed_value(doc.query(sel).unwrap(), p)
                .unwrap_or_default()
        };
        assert_eq!(v(&doc, "#x", "min-width"), "50%");
        assert_eq!(v(&doc, "#x", "max-width"), "100px", "em resolved");
        assert_eq!(v(&doc, "#x", "min-height"), "3vh");
        assert_eq!(v(&doc, "#x", "top"), "2rem");
        assert_eq!(v(&doc, "#x", "left"), "auto");
        assert_eq!(v(&doc, "#x", "flex-basis"), "calc(50% + 10px)");
        assert_eq!(v(&doc, "#x", "height"), "20px", "used, from layout");
        assert_eq!(
            v(&doc, "#x", "scrollbar-color"),
            "rgb(255, 0, 0) rgb(0, 0, 255)"
        );
        assert!(
            v(&doc, "#x", "transform").starts_with("rotate("),
            "{}",
            v(&doc, "#x", "transform")
        );
        assert!(
            v(&doc, "#x", "box-shadow").contains("3px"),
            "{}",
            v(&doc, "#x", "box-shadow")
        );
        assert_eq!(v(&doc, "#x", "border-radius"), "5px 10% 0px 0px");
        assert_eq!(v(&doc, "#x", "border-top-left-radius"), "5px");
        assert_eq!(v(&doc, "#x", "border-top-right-radius"), "10%");
        assert_eq!(v(&doc, "#x", "line-height"), "normal");
        assert_eq!(v(&doc, "#y", "line-height"), "1.5");
        assert_eq!(v(&doc, "#z", "line-height"), "20px");
        assert_eq!(v(&doc, "#z", "display"), "inline-block");
        assert_eq!(v(&doc, "#x", "visibility"), "hidden");
        assert_eq!(v(&doc, "#x", "overflow"), "hidden auto");
        assert_eq!(v(&doc, "#x", "user-select"), "none", "the raw bag");
        assert_eq!(v(&doc, "#x", "outline-width"), "2px");
        assert_eq!(v(&doc, "#x", "no-such-property"), "");
    }
}
