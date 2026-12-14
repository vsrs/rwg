//! Animated values: the properties an animation can drive, their values
//! and how two of them interpolate.

use super::*;
use rwg_value::names::ident;

/// A property transitions can animate: the paint-only ones (ADR-0094,
/// ADR-0095) and the ones that move layout (ADR-0096).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnimProp {
    Opacity,
    Color,
    BackgroundColor,
    BorderTopColor,
    BorderRightColor,
    BorderBottomColor,
    BorderLeftColor,
    OutlineColor,
    ScrollbarColor,
    /// `caret-color` (ADR-0143)
    CaretColor,
    /// typed from the raw text (ADR-0095)
    Transform,
    BoxShadow,
    BorderRadius,
    OutlineWidth,
    OutlineOffset,
    /// visible while a transition to or from `visible` runs (ADR-0103)
    Visibility,
    // --- layout (ADR-0096) ---
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    Top,
    Right,
    Bottom,
    Left,
    BorderTopWidth,
    BorderRightWidth,
    BorderBottomWidth,
    BorderLeftWidth,
    FlexGrow,
    FlexShrink,
    FlexBasis,
    RowGap,
    ColumnGap,
    FontSize,
    FontWeight,
    LetterSpacing,
    LineHeight,
    TextIndent,
    /// with `allow-discrete`: the shown value while a transition to or
    /// from `none` runs (ADR-0107)
    Display,
}

impl AnimProp {
    pub(crate) const ALL: [AnimProp; 49] = [
        AnimProp::Opacity,
        AnimProp::Color,
        AnimProp::BackgroundColor,
        AnimProp::BorderTopColor,
        AnimProp::BorderRightColor,
        AnimProp::BorderBottomColor,
        AnimProp::BorderLeftColor,
        AnimProp::OutlineColor,
        AnimProp::ScrollbarColor,
        AnimProp::CaretColor,
        AnimProp::Transform,
        AnimProp::BoxShadow,
        AnimProp::BorderRadius,
        AnimProp::OutlineWidth,
        AnimProp::OutlineOffset,
        AnimProp::Visibility,
        AnimProp::Width,
        AnimProp::Height,
        AnimProp::MinWidth,
        AnimProp::MinHeight,
        AnimProp::MaxWidth,
        AnimProp::MaxHeight,
        AnimProp::MarginTop,
        AnimProp::MarginRight,
        AnimProp::MarginBottom,
        AnimProp::MarginLeft,
        AnimProp::PaddingTop,
        AnimProp::PaddingRight,
        AnimProp::PaddingBottom,
        AnimProp::PaddingLeft,
        AnimProp::Top,
        AnimProp::Right,
        AnimProp::Bottom,
        AnimProp::Left,
        AnimProp::BorderTopWidth,
        AnimProp::BorderRightWidth,
        AnimProp::BorderBottomWidth,
        AnimProp::BorderLeftWidth,
        AnimProp::FlexGrow,
        AnimProp::FlexShrink,
        AnimProp::FlexBasis,
        AnimProp::RowGap,
        AnimProp::ColumnGap,
        AnimProp::FontSize,
        AnimProp::FontWeight,
        AnimProp::LetterSpacing,
        AnimProp::LineHeight,
        AnimProp::TextIndent,
        AnimProp::Display,
    ];

    /// The names `transition-property` may select it by: its own first
    /// (that's `propertyName` in the events), then its shorthands.
    pub(crate) fn names(self) -> &'static [&'static str] {
        use AnimProp::*;
        match self {
            Opacity => &["opacity"],
            Color => &[ident::COLOR],
            BackgroundColor => &["background-color", ident::BACKGROUND],
            BorderTopColor => &["border-top-color", "border-color", "border-top", "border"],
            BorderRightColor => &[
                "border-right-color",
                "border-color",
                "border-right",
                "border",
            ],
            BorderBottomColor => &[
                "border-bottom-color",
                "border-color",
                "border-bottom",
                "border",
            ],
            BorderLeftColor => &["border-left-color", "border-color", "border-left", "border"],
            OutlineColor => &["outline-color", "outline"],
            ScrollbarColor => &["scrollbar-color"],
            CaretColor => &["caret-color"],
            Transform => &[ident::TRANSFORM],
            BoxShadow => &[ident::BOX_SHADOW],
            BorderRadius => &[
                "border-radius",
                "border-top-left-radius",
                "border-top-right-radius",
                "border-bottom-right-radius",
                "border-bottom-left-radius",
            ],
            OutlineWidth => &["outline-width", "outline"],
            OutlineOffset => &["outline-offset"],
            Visibility => &["visibility"],
            Width => &[ident::WIDTH],
            Height => &[ident::HEIGHT],
            MinWidth => &["min-width"],
            MinHeight => &["min-height"],
            MaxWidth => &["max-width"],
            MaxHeight => &["max-height"],
            MarginTop => &["margin-top", "margin"],
            MarginRight => &["margin-right", "margin"],
            MarginBottom => &["margin-bottom", "margin"],
            MarginLeft => &["margin-left", "margin"],
            PaddingTop => &["padding-top", "padding"],
            PaddingRight => &["padding-right", "padding"],
            PaddingBottom => &["padding-bottom", "padding"],
            PaddingLeft => &["padding-left", "padding"],
            Top => &["top", "inset"],
            Right => &["right", "inset"],
            Bottom => &["bottom", "inset"],
            Left => &["left", "inset"],
            BorderTopWidth => &["border-top-width", "border-width", "border-top", "border"],
            BorderRightWidth => &[
                "border-right-width",
                "border-width",
                "border-right",
                "border",
            ],
            BorderBottomWidth => &[
                "border-bottom-width",
                "border-width",
                "border-bottom",
                "border",
            ],
            BorderLeftWidth => &["border-left-width", "border-width", "border-left", "border"],
            FlexGrow => &["flex-grow", "flex"],
            FlexShrink => &["flex-shrink", "flex"],
            FlexBasis => &["flex-basis", "flex"],
            RowGap => &["row-gap", "gap"],
            ColumnGap => &["column-gap", "gap"],
            FontSize => &["font-size", "font"],
            FontWeight => &["font-weight", "font"],
            LetterSpacing => &["letter-spacing"],
            LineHeight => &["line-height", "font"],
            TextIndent => &["text-indent"],
            Display => &["display"],
        }
    }

    /// Descendants inherit it: animating it restyles the subtree.
    pub(crate) fn inherited(self) -> bool {
        use AnimProp::*;
        matches!(
            self,
            Color
                | ScrollbarColor
                | CaretColor
                | Visibility
                | FontSize
                | FontWeight
                | LetterSpacing
                | LineHeight
                | TextIndent
        )
    }

    /// Animating it moves boxes: each frame relayouts (ADR-0096). The
    /// layout properties are declared last, from `Width` on.
    pub(crate) fn layout(self) -> bool {
        (self as u8) >= (AnimProp::Width as u8)
    }

    /// Painted outside the border box, or somewhere else: a frame must
    /// repaint where it was too.
    pub(crate) fn moves_ink(self) -> bool {
        matches!(
            self,
            AnimProp::Transform
                | AnimProp::BoxShadow
                | AnimProp::OutlineWidth
                | AnimProp::OutlineOffset
        )
    }

    pub(crate) fn get(self, cs: &ComputedStyle) -> AnimValue {
        use AnimProp::*;
        use AnimValue::Number as N;
        // `em` is px as far as interpolation goes (its computed value), so
        // `100px` and `20em` interpolate
        #[allow(non_snake_case)]
        let L = |l: rwg_css::values::LengthValue| {
            AnimValue::Length(match l {
                rwg_css::values::LengthValue::Em(v) => {
                    rwg_css::values::LengthValue::Dip(v * cs.font_size)
                }
                l => l,
            })
        };
        match self {
            Opacity => N(cs.opacity),
            Color => AnimValue::Color(cs.color),
            BackgroundColor => AnimValue::Color(cs.background_color),
            BorderTopColor => AnimValue::Color(cs.border_color.top),
            BorderRightColor => AnimValue::Color(cs.border_color.right),
            BorderBottomColor => AnimValue::Color(cs.border_color.bottom),
            BorderLeftColor => AnimValue::Color(cs.border_color.left),
            OutlineColor => AnimValue::Color(cs.outline_color()),
            ScrollbarColor => {
                let (thumb, track) = cs.inh().scrollbar_color;
                AnimValue::ColorPair(thumb, track)
            }
            CaretColor => AnimValue::Color(cs.inh().caret_color.unwrap_or(cs.color)),
            Transform => match cs.raw_get(ident::TRANSFORM) {
                None => AnimValue::Transform(Vec::new()),
                Some(src) => rwg_css::transform::parse(src)
                    .map_or_else(|| AnimValue::Raw(src.into()), AnimValue::Transform),
            },
            BoxShadow => match cs.raw_get(ident::BOX_SHADOW) {
                None => AnimValue::Shadows(Vec::new()),
                Some(src) => rwg_css::shadow::parse(src)
                    .map_or_else(|| AnimValue::Raw(src.into()), AnimValue::Shadows),
            },
            BorderRadius => {
                let r = cs.border_radius;
                let p = cs.rare().border_radius_pct;
                AnimValue::Radii([r.tl, r.tr, r.br, r.bl, p[0], p[1], p[2], p[3]])
            }
            OutlineWidth => N(cs.rare().outline_width),
            OutlineOffset => N(cs.rare().outline_offset),
            Visibility => AnimValue::Visibility(cs.visibility),
            Width => L(cs.width),
            Height => L(cs.height),
            MinWidth => L(cs.min_width),
            MinHeight => L(cs.min_height),
            MaxWidth => L(cs.max_width),
            MaxHeight => L(cs.max_height),
            MarginTop => L(cs.margin.top),
            MarginRight => L(cs.margin.right),
            MarginBottom => L(cs.margin.bottom),
            MarginLeft => L(cs.margin.left),
            PaddingTop => L(cs.padding.top),
            PaddingRight => L(cs.padding.right),
            PaddingBottom => L(cs.padding.bottom),
            PaddingLeft => L(cs.padding.left),
            Top => L(cs.inset.top),
            Right => L(cs.inset.right),
            Bottom => L(cs.inset.bottom),
            Left => L(cs.inset.left),
            BorderTopWidth => N(cs.border_width.top),
            BorderRightWidth => N(cs.border_width.right),
            BorderBottomWidth => N(cs.border_width.bottom),
            BorderLeftWidth => N(cs.border_width.left),
            FlexGrow => N(cs.flex_grow),
            FlexShrink => N(cs.flex_shrink),
            FlexBasis => L(cs.flex_basis),
            RowGap => L(cs.row_gap),
            ColumnGap => L(cs.column_gap),
            FontSize => N(cs.font_size),
            FontWeight => N(cs.font_weight as f32),
            LetterSpacing => N(cs.inh().letter_spacing),
            LineHeight => AnimValue::LineHeight(cs.line_height),
            TextIndent => N(cs.inh().text_indent),
            Display => AnimValue::Display(cs.display),
        }
    }

    pub(crate) fn set(self, cs: &mut ComputedStyle, v: AnimValue) {
        use AnimProp::*;
        use AnimValue::{Length as L, Number as N};
        match (self, v) {
            (Opacity, N(x)) => cs.opacity = x.clamp(0.0, 1.0),
            (Color, AnimValue::Color(c)) => cs.color = c,
            (BackgroundColor, AnimValue::Color(c)) => cs.background_color = c,
            (BorderTopColor, AnimValue::Color(c)) => cs.border_color.top = c,
            (BorderRightColor, AnimValue::Color(c)) => cs.border_color.right = c,
            (BorderBottomColor, AnimValue::Color(c)) => cs.border_color.bottom = c,
            (BorderLeftColor, AnimValue::Color(c)) => cs.border_color.left = c,
            (OutlineColor, AnimValue::Color(c)) => {
                cs.rare_mut().outline_color = c;
                cs.current_color &= !rwg_css::properties::current_color::OUTLINE;
            }
            (ScrollbarColor, AnimValue::ColorPair(a, b)) => cs.inh_mut().scrollbar_color = (a, b),
            (CaretColor, AnimValue::Color(c)) => cs.inh_mut().caret_color = Some(c),
            (Transform, AnimValue::Transform(l)) => {
                set_raw(cs, ident::TRANSFORM, rwg_css::transform::to_css(&l))
            }
            (BoxShadow, AnimValue::Shadows(l)) => {
                set_raw(cs, ident::BOX_SHADOW, rwg_css::shadow::to_css(&l))
            }
            (Transform, AnimValue::Raw(t)) => set_raw(cs, ident::TRANSFORM, t.to_string()),
            (BoxShadow, AnimValue::Raw(t)) => set_raw(cs, ident::BOX_SHADOW, t.to_string()),
            (BorderRadius, AnimValue::Radii(v)) => {
                // px and % parts interpolate apart, as `calc()` does
                let r = &mut cs.border_radius;
                (r.tl, r.tr, r.br, r.bl) = (v[0], v[1], v[2], v[3]);
                let pct = [v[4].max(0.0), v[5].max(0.0), v[6].max(0.0), v[7].max(0.0)];
                if cs.rare().border_radius_pct != pct {
                    cs.rare_mut().border_radius_pct = pct;
                }
                // keep paint's shortcut past the rare block true (ADR-0115)
                cs.radius_pct = pct != [0.0; 4];
            }
            (OutlineWidth, N(x)) => cs.rare_mut().outline_width = x.max(0.0),
            (OutlineOffset, N(x)) => cs.rare_mut().outline_offset = x,
            (Visibility, AnimValue::Visibility(v)) => cs.visibility = v,
            (Width, L(l)) => cs.width = l,
            (Height, L(l)) => cs.height = l,
            (MinWidth, L(l)) => cs.min_width = l,
            (MinHeight, L(l)) => cs.min_height = l,
            (MaxWidth, L(l)) => cs.max_width = l,
            (MaxHeight, L(l)) => cs.max_height = l,
            (MarginTop, L(l)) => cs.margin.top = l,
            (MarginRight, L(l)) => cs.margin.right = l,
            (MarginBottom, L(l)) => cs.margin.bottom = l,
            (MarginLeft, L(l)) => cs.margin.left = l,
            (PaddingTop, L(l)) => cs.padding.top = l,
            (PaddingRight, L(l)) => cs.padding.right = l,
            (PaddingBottom, L(l)) => cs.padding.bottom = l,
            (PaddingLeft, L(l)) => cs.padding.left = l,
            (Top, L(l)) => cs.inset.top = l,
            (Right, L(l)) => cs.inset.right = l,
            (Bottom, L(l)) => cs.inset.bottom = l,
            (Left, L(l)) => cs.inset.left = l,
            (BorderTopWidth, N(x)) => cs.border_width.top = x.max(0.0),
            (BorderRightWidth, N(x)) => cs.border_width.right = x.max(0.0),
            (BorderBottomWidth, N(x)) => cs.border_width.bottom = x.max(0.0),
            (BorderLeftWidth, N(x)) => cs.border_width.left = x.max(0.0),
            (FlexGrow, N(x)) => cs.flex_grow = x.max(0.0),
            (FlexShrink, N(x)) => cs.flex_shrink = x.max(0.0),
            (FlexBasis, L(l)) => cs.flex_basis = l,
            (RowGap, L(l)) => cs.row_gap = l,
            (ColumnGap, L(l)) => cs.column_gap = l,
            (FontSize, N(x)) => cs.font_size = x.max(0.0),
            // CSS Fonts: a weight interpolates as a number, 1..=1000
            (FontWeight, N(x)) => cs.font_weight = x.round().clamp(1.0, 1000.0) as u16,
            (LetterSpacing, N(x)) => cs.inh_mut().letter_spacing = x,
            (LineHeight, AnimValue::LineHeight(h)) => cs.line_height = h,
            (TextIndent, N(x)) => cs.inh_mut().text_indent = x,
            (Display, AnimValue::Display(d)) => cs.display = d,
            _ => {}
        }
    }
}

/// Put `value` in the style's raw bag under `name`, where paint reads it.
pub(super) fn set_raw(cs: &mut ComputedStyle, name: &str, value: String) {
    let raw = &mut cs.rare_mut().raw;
    match raw.iter_mut().find(|(k, _)| k == name) {
        Some(slot) => slot.1 = value,
        None => raw.push((name.to_string(), value)),
    }
}

/// An animated property's value.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum AnimValue {
    Number(f32),
    Color(Color),
    ColorPair(Color, Color),
    /// `none` is the empty list
    Transform(Vec<rwg_css::transform::TransformFn>),
    Shadows(Vec<rwg_css::shadow::BoxShadow>),
    /// raw text the typed parser doesn't take (a `%` translate, ...): it
    /// doesn't interpolate
    Raw(Rc<str>),
    /// a length (ADR-0096)
    Length(rwg_css::values::LengthValue),
    /// `border-radius`: top-left, top-right, bottom-right, bottom-left in
    /// px, then the same four `%` parts (ADR-0115)
    Radii([f32; 8]),
    LineHeight(rwg_css::properties::LineHeight),
    Visibility(rwg_css::properties::Visibility),
    Display(rwg_css::properties::Display),
}

impl AnimValue {
    /// Whether `self` -> `to` interpolates; if not, a transition runs only
    /// with `transition-behavior: allow-discrete`, flipping half-way.
    pub(crate) fn interpolates_to(&self, to: &AnimValue) -> bool {
        match (self, to) {
            (AnimValue::Number(_), AnimValue::Number(_))
            | (AnimValue::Color(_), AnimValue::Color(_))
            | (AnimValue::ColorPair(..), AnimValue::ColorPair(..))
            | (AnimValue::Transform(_), AnimValue::Transform(_))
            | (AnimValue::Radii(_), AnimValue::Radii(_)) => true,
            // CSS: interpolable when one end is `visible`
            (AnimValue::Visibility(a), AnimValue::Visibility(b)) => {
                use rwg_css::properties::Visibility as V;
                *a == V::Visible || *b == V::Visible
            }
            (AnimValue::Length(a), AnimValue::Length(b)) => lerp_length(*a, *b, 0.5).is_some(),
            (AnimValue::LineHeight(a), AnimValue::LineHeight(b)) => {
                lerp_line_height(*a, *b, 0.5).is_some()
            }
            (AnimValue::Shadows(a), AnimValue::Shadows(b)) => {
                rwg_css::shadow::interpolate(a, b, 0.0, mix).is_some()
            }
            _ => false,
        }
    }

    /// `self` -> `to` at eased progress `p` (may lie outside 0..=1 for an
    /// overshooting curve). A pair that doesn't interpolate flips at 0.5.
    pub(crate) fn lerp(&self, to: &AnimValue, p: f32) -> AnimValue {
        match (self, to) {
            (AnimValue::Number(a), AnimValue::Number(b)) => AnimValue::Number(a + (b - a) * p),
            (AnimValue::Color(a), AnimValue::Color(b)) => AnimValue::Color(mix(*a, *b, p)),
            (AnimValue::ColorPair(a0, a1), AnimValue::ColorPair(b0, b1)) => {
                AnimValue::ColorPair(mix(*a0, *b0, p), mix(*a1, *b1, p))
            }
            (AnimValue::Transform(a), AnimValue::Transform(b)) => {
                AnimValue::Transform(rwg_css::transform::interpolate(a, b, p))
            }
            (AnimValue::Length(a), AnimValue::Length(b)) => match lerp_length(*a, *b, p) {
                Some(l) => AnimValue::Length(l),
                None => discrete(self, to, p),
            },
            (AnimValue::Visibility(a), AnimValue::Visibility(b)) if self.interpolates_to(to) => {
                // visible for the whole way between, the ends exact
                AnimValue::Visibility(if p <= 0.0 {
                    *a
                } else if p >= 1.0 {
                    *b
                } else {
                    rwg_css::properties::Visibility::Visible
                })
            }
            (AnimValue::Display(a), AnimValue::Display(b))
                if *a == rwg_css::properties::Display::None
                    || *b == rwg_css::properties::Display::None =>
            {
                // CSS Display: shown for the whole way between, `none` only
                // at its end (ADR-0107)
                AnimValue::Display(
                    if p >= 1.0 || (p > 0.0 && *a == rwg_css::properties::Display::None) {
                        *b
                    } else {
                        *a
                    },
                )
            }
            (AnimValue::Radii(a), AnimValue::Radii(b)) => {
                AnimValue::Radii(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * p))
            }
            (AnimValue::LineHeight(a), AnimValue::LineHeight(b)) => {
                match lerp_line_height(*a, *b, p) {
                    Some(h) => AnimValue::LineHeight(h),
                    None => discrete(self, to, p),
                }
            }
            (AnimValue::Shadows(a), AnimValue::Shadows(b)) => {
                match rwg_css::shadow::interpolate(a, b, p, mix) {
                    Some(l) => AnimValue::Shadows(l),
                    None => discrete(self, to, p),
                }
            }
            _ => discrete(self, to, p),
        }
    }
}

/// Lengths interpolate when they're in the same unit, or both in px / %
/// (mixed into `px + %`, the `calc()` layout already resolves). `auto` and
/// the min / max / clamp expressions don't (ADR-0096).
pub(super) fn lerp_length(
    a: rwg_css::values::LengthValue,
    b: rwg_css::values::LengthValue,
    p: f32,
) -> Option<rwg_css::values::LengthValue> {
    use rwg_css::values::LengthValue as L;
    let l = |x: f32, y: f32| x + (y - x) * p;
    Some(match (a, b) {
        (L::Dip(x), L::Dip(y)) => L::Dip(l(x, y)),
        (L::Percent(x), L::Percent(y)) => L::Percent(l(x, y)),
        (L::Em(x), L::Em(y)) => L::Em(l(x, y)),
        (L::Rem(x), L::Rem(y)) => L::Rem(l(x, y)),
        (L::Vw(x), L::Vw(y)) => L::Vw(l(x, y)),
        (L::Vh(x), L::Vh(y)) => L::Vh(l(x, y)),
        (L::Vmin(x), L::Vmin(y)) => L::Vmin(l(x, y)),
        (L::Vmax(x), L::Vmax(y)) => L::Vmax(l(x, y)),
        _ => {
            let parts = |v: L| match v {
                L::Dip(x) => Some((x, 0.0)),
                L::Percent(q) => Some((0.0, q)),
                L::Calc { .. } => v.calc_parts(),
                _ => None,
            };
            let ((ax, aq), (bx, bq)) = (parts(a)?, parts(b)?);
            L::calc(l(ax, bx), l(aq, bq))?
        }
    })
}

/// `line-height`: numbers with numbers, lengths with lengths; `normal`
/// doesn't interpolate.
pub(super) fn lerp_line_height(
    a: rwg_css::properties::LineHeight,
    b: rwg_css::properties::LineHeight,
    p: f32,
) -> Option<rwg_css::properties::LineHeight> {
    use rwg_css::properties::LineHeight as H;
    match (a, b) {
        (H::Number(x), H::Number(y)) => Some(H::Number(x + (y - x) * p)),
        (H::Length(x), H::Length(y)) => lerp_length(x, y, p).map(H::Length),
        _ => None,
    }
}

/// `auto` as an animated length.
pub(super) const AUTO: AnimValue = AnimValue::Length(rwg_css::values::LengthValue::Auto);

/// `width` / `height` from a length to `auto` with `interpolate-size:
/// allow-keywords` (ADR-0109): it runs to the size `auto` lays out to,
/// measured once the frame's layout knows it. (From `auto` the restyle
/// already put the measured size in the before-change style.)
pub(super) fn to_auto(
    prop: AnimProp,
    from: &AnimValue,
    to: &AnimValue,
    after: &ComputedStyle,
) -> bool {
    matches!(prop, AnimProp::Width | AnimProp::Height)
        && *to == AUTO
        && after.inh().interpolate_size
        && matches!(from, AnimValue::Length(l)
            if lerp_length(*l, rwg_css::values::LengthValue::Dip(0.0), 0.5).is_some())
}

/// A discrete step: the start value before half-way, the end value after.
pub(super) fn discrete(from: &AnimValue, to: &AnimValue, p: f32) -> AnimValue {
    if p < 0.5 { from.clone() } else { to.clone() }
}

/// Colours interpolate in premultiplied sRGB (CSS Color 4's rule for the
/// legacy colour syntaxes): fading to `transparent` doesn't pass through
/// grey.
pub(crate) fn mix(a: Color, b: Color, p: f32) -> Color {
    a.mix_premultiplied(b, p)
}
