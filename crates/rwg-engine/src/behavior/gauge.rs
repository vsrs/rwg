//! The `progress` and `meter` behaviors: a bar for the element's value
//! (ADR-0265).

use super::*;
use rwg_css::properties::{Display, Visibility};
use rwg_value::names::ident;

/// `<progress>` and `<meter>` (ADR-0265). The element is the track - its
/// own background, border and corners - and the behavior fills the part
/// of its content box the value takes with the virtual part `bar`
/// (ADR-0062): `progress bar { background-color: ... }`. A `<meter>`'s
/// bar has the class of the region its value is in, as HTML defines it -
/// `optimum`, `suboptimum` or `even-less-good` - for the theme to colour;
/// a `<progress>` without a `value` is indeterminate: no bar, and
/// `:indeterminate`. The bar starts at the inline start (the right in a
/// right-to-left element). In script the attributes are properties
/// (`el.value`, `el.max`, ...; `progress.position`).
/// The separate `progress-indeterminate` behavior opts into a moving busy
/// segment when no value is available; ordinary `progress` stays unchanged.
#[derive(Default)]
pub(crate) struct Gauge {
    /// Opt-in busy segment, driven by engine time rather than a script timer.
    animated: bool,
    epoch: Option<f64>,
    /// on a `<meter>` (else a `<progress>`): its script properties
    meter: bool,
    /// the bar and its style, as `on_frame` placed it
    bar: Option<(Rect, Rc<ComputedStyle>)>,
    /// value, min, max - for a screen reader
    #[cfg(feature = "a11y")]
    range: Option<(f64, f64, f64)>,
}

/// A number attribute of `node`, if it parses as a finite one.
fn number(dom: &Dom, node: NodeId, name: &str) -> Option<f64> {
    dom.get_attribute(node, name)?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

/// What a gauge shows: the filled fraction, the bar's class and its
/// `(value, min, max)`; `None` for an indeterminate `<progress>`.
pub(crate) fn reading(dom: &Dom, node: NodeId) -> Option<(f64, &'static str, (f64, f64, f64))> {
    let el = dom.node(node).as_element()?;
    if &*el.name == ident::PROGRESS {
        let max = number(dom, node, "max").filter(|&m| m > 0.0).unwrap_or(1.0);
        let value = number(dom, node, ident::VALUE)?.clamp(0.0, max);
        return Some((value / max, "", (value, 0.0, max)));
    }
    // HTML's meter: the bounds in order, then the region of the value
    let (min, max, low, high, optimum) = meter_bounds(dom, node);
    let value = number(dom, node, ident::VALUE)
        .unwrap_or(0.0)
        .clamp(min, max);
    let region = if optimum < low {
        if value <= low {
            "optimum"
        } else if value <= high {
            "suboptimum"
        } else {
            "even-less-good"
        }
    } else if optimum > high {
        if value >= high {
            "optimum"
        } else if value >= low {
            "suboptimum"
        } else {
            "even-less-good"
        }
    } else if (low..=high).contains(&value) {
        "optimum"
    } else {
        "suboptimum"
    };
    let fraction = if max > min {
        (value - min) / (max - min)
    } else {
        0.0
    };
    Some((fraction, region, (value, min, max)))
}

/// A `<meter>`'s min, max, low, high and optimum, defaulted and clamped
/// as HTML has them.
fn meter_bounds(dom: &Dom, node: NodeId) -> (f64, f64, f64, f64, f64) {
    let min = number(dom, node, "min").unwrap_or(0.0);
    let max = number(dom, node, "max").unwrap_or(1.0).max(min);
    let low = number(dom, node, "low").unwrap_or(min).clamp(min, max);
    let high = number(dom, node, "high").unwrap_or(max).clamp(low, max);
    let optimum = number(dom, node, "optimum")
        .unwrap_or((min + max) / 2.0)
        .clamp(min, max);
    (min, max, low, high, optimum)
}

const PROGRESS: &[ScriptProperty] = &[
    ScriptProperty::read_write(ident::VALUE),
    ScriptProperty::read_write("max"),
    ScriptProperty::read_only(ident::POSITION),
];
const METER: &[ScriptProperty] = &[
    ScriptProperty::read_write(ident::VALUE),
    ScriptProperty::read_write("min"),
    ScriptProperty::read_write("max"),
    ScriptProperty::read_write("low"),
    ScriptProperty::read_write("high"),
    ScriptProperty::read_write("optimum"),
];

impl Gauge {
    pub(crate) fn indeterminate_progress() -> Self {
        Self {
            animated: true,
            ..Self::default()
        }
    }

    pub(crate) fn progress() -> Self {
        Gauge::default()
    }

    pub(crate) fn meter() -> Self {
        Gauge {
            meter: true,
            ..Gauge::default()
        }
    }
}

impl Behavior for Gauge {
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let node = ctx.node;
        let read = reading(ctx.dom(), node);
        #[cfg(feature = "a11y")]
        {
            self.range = read.map(|(_, _, r)| r);
        }
        // a `<progress>` with no value
        let indeterminate = read.is_none();
        if ctx.dom().has_state(node, StateKind::Indeterminate) != indeterminate {
            ctx.set_state(node, StateKind::Indeterminate, indeterminate);
        }
        let content = ctx.d.layout.get(node).map(|b| b.content_box);
        // Hidden ancestors can retain layout entries. A native view starts a
        // separate presentation tree; its owner's ancestors do not hide it.
        let mut visible = self.animated && indeterminate;
        if visible {
            for n in std::iter::once(node).chain(ctx.dom().ancestors(node)) {
                if ctx.d.styles.get(&n).is_some_and(|s| {
                    s.display == Display::None || s.visibility != Visibility::Visible
                }) {
                    visible = false;
                    break;
                }
                if ctx.d.is_view_root(n) {
                    break;
                }
            }
        }
        if !indeterminate || !visible {
            self.epoch = None;
        }
        let rtl = ctx.style().is_some_and(|s| s.direction.is_rtl());
        let bar = match (read, content) {
            (Some((fraction, class, _)), Some(c)) => {
                let classes: &[&str] = if class.is_empty() { &[] } else { &[class] };
                ctx.virtual_style(ident::BAR, classes).map(|style| {
                    let w = c.w * fraction as f32;
                    let x = if rtl { c.right() - w } else { c.x };
                    (Rect::new(x, c.y, w, c.h), style)
                })
            }
            (None, Some(c)) if visible && c.w > 0.0 && c.h > 0.0 => {
                let width = c.w * 0.3;
                let reduced = ctx.d.stylist.media.reduced_motion;
                let now = ctx.now();
                let epoch = *self.epoch.get_or_insert(now);
                let offset = if reduced {
                    (c.w - width) / 2.0
                } else {
                    ctx.request_frame();
                    let phase = ((now - epoch).max(0.0) % 1400.0) as f32 / 1400.0;
                    phase * (c.w + width) - width
                };
                let start = offset.max(0.0);
                let end = (offset + width).min(c.w);
                let x = if rtl { c.right() - end } else { c.x + start };
                ctx.virtual_style(ident::BAR, &[])
                    .map(|style| (Rect::new(x, c.y, (end - start).max(0.0), c.h), style))
            }
            _ => None,
        };
        let changed = match (&self.bar, &bar) {
            (Some((r0, s0)), Some((r1, s1))) => r0 != r1 || !Rc::ptr_eq(s0, s1),
            (None, None) => false,
            _ => true,
        };
        self.bar = bar;
        if changed {
            ctx.request_paint_subtree();
        }
    }

    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        let Some((r, s)) = &self.bar else {
            return;
        };
        if r.w <= 0.0 || s.background_color.a == 0 {
            return;
        }
        let radius = s.corner_radii(r.w, r.h).tl.min(r.w / 2.0).min(r.h / 2.0);
        ctx.canvas
            .fill_round_rect(*r, rwg_gfx::Corners::uniform(radius), s.background_color);
    }

    #[cfg(feature = "a11y")]
    fn describe(&self, _node: NodeId) -> Option<Describe> {
        Some(Describe {
            range: self.range,
            ..Describe::default()
        })
    }

    fn script_properties(&self) -> &'static [ScriptProperty] {
        if self.meter { METER } else { PROGRESS }
    }

    fn get_property(
        &mut self,
        node: NodeId,
        name: &str,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Value> {
        if !self.script_properties().iter().any(|p| p.name == name) {
            return None;
        }
        let dom = ctx.dom();
        let read = reading(dom, node);
        let v = match name {
            // -1 while indeterminate, as HTML has it
            ident::POSITION => read.map_or(-1.0, |(f, _, _)| f),
            ident::VALUE => read.map_or(0.0, |(_, _, (v, _, _))| v),
            "max" if !self.meter => read.map_or_else(
                || number(dom, node, "max").filter(|&m| m > 0.0).unwrap_or(1.0),
                |(_, _, (_, _, m))| m,
            ),
            _ => {
                let (min, max, low, high, optimum) = meter_bounds(dom, node);
                match name {
                    "min" => min,
                    "max" => max,
                    "low" => low,
                    "high" => high,
                    _ => optimum,
                }
            }
        };
        Some(Value::Float(v))
    }

    fn set_property(
        &mut self,
        node: NodeId,
        name: &str,
        value: &Value,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<(), String>> {
        if !self
            .script_properties()
            .iter()
            .any(|p| p.name == name && p.writable)
        {
            return None;
        }
        let v = match value {
            Value::Int(i) => f64::from(*i),
            Value::Int64(i) => *i as f64,
            Value::Float(f) => *f,
            Value::String(s) => s.trim().parse().unwrap_or(f64::NAN),
            _ => f64::NAN,
        };
        if !v.is_finite() {
            return Some(Err(format!("TypeError: {name} must be a finite number")));
        }
        ctx.set_attribute(node, name, &v.to_string());
        Some(Ok(()))
    }
}
