//! `<plot-view>`: a native element that draws `y = f(x)` (ADR-0273's
//! paths) - a Rust `Behavior` that a page uses like any element.
//!
//! - **Script:** `plot.plot("2x+1")` adds a curve using the session's
//!   names. At the limit of three, pass the expression to replace as
//!   the second argument. Invalid expressions throw before replacement.
//!   Call `plot.replot()` after names change;
//!   `plot.unplot(text)`, `plot.clear()`,
//!   `plot.home()` back to the origin. Read `plot.count`, `plot.curves`
//!   (texts) and `plot.curveClasses` (palette entries) for the legend.
//! - **Input:** the wheel zooms around the pointer, a drag pans, a double
//!   click goes home; hovering traces each curve at the pointer's `x`.
//! - **Style:** CSS gives the colours through virtual parts (no DOM
//!   children): `plot-view grid`, `axis`, `label` (also the font) and
//!   `curve.c1` .. `curve.c3`.
//! - **Work off the UI thread:** every change of curves or view sends the
//!   visible range to the element's own worker, which samples the curves
//!   and posts back through a `DocumentRemote`; the paint maps whatever
//!   samples it has to the current view, so a pan never waits for them.

use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use rwg::css::ComputedStyle;
use rwg::dom::NodeId;
use rwg::events::{Event, EventKind, EventType};
use rwg::gfx::{LineCap, LineJoin, PathBuilder, Stroke, TextRun};
use rwg::{Behavior, BehaviorCtx, Color, Document, DocumentRemote, Point, Rect, Value};
use rwg_engine::behavior::{BehaviorFrameCtx, BehaviorPaintCtx};

use crate::calc::Expr;

/// Curves a plot holds at most; CSS colours `curve.c1` .. `c3`.
const MAX_CURVES: usize = 3;
const CURVE_CLASSES: [&str; MAX_CURVES] = ["c1", "c2", "c3"];
/// How far apart grid lines are at least, in px.
const GRID_PX: f64 = 70.0;
/// The view a plot starts with and goes home to: px per unit.
const HOME_SCALE: f64 = 40.0;

/// What part of the plane the element shows: the point at its middle and
/// px per unit, the same on both axes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    cx: f64,
    cy: f64,
    scale: f64,
}

impl View {
    const HOME: View = View {
        cx: 0.0,
        cy: 0.0,
        scale: HOME_SCALE,
    };

    fn to_screen(self, b: Rect, x: f64, y: f64) -> Point {
        Point::new(
            (b.x as f64 + b.w as f64 / 2.0 + (x - self.cx) * self.scale) as f32,
            (b.y as f64 + b.h as f64 / 2.0 - (y - self.cy) * self.scale) as f32,
        )
    }

    fn to_plane(self, b: Rect, p: Point) -> (f64, f64) {
        (
            self.cx + (p.x as f64 - b.x as f64 - b.w as f64 / 2.0) / self.scale,
            self.cy - (p.y as f64 - b.y as f64 - b.h as f64 / 2.0) / self.scale,
        )
    }

    /// The plane's visible range: (x0, x1, y0, y1).
    fn range(self, b: Rect) -> (f64, f64, f64, f64) {
        let (hw, hh) = (b.w as f64 / 2.0 / self.scale, b.h as f64 / 2.0 / self.scale);
        (self.cx - hw, self.cx + hw, self.cy - hh, self.cy + hh)
    }
}

/// What the worker is asked: the curves over a range, `n` samples each.
struct Job {
    curves_gen: u64,
    exprs: Vec<Arc<Expr>>,
    range: (f64, f64, f64, f64),
    n: usize,
}

/// What it answers: each curve as runs of points (broken where it has no
/// value or jumps across an asymptote), for the curves of `curves_gen`.
#[derive(Default)]
struct Samples {
    curves_gen: u64,
    curves: Vec<Vec<Vec<(f64, f64)>>>,
}

fn sample(job: &Job) -> Samples {
    let (x0, x1, y0, y1) = job.range;
    // a little past each side, so a short pan has samples to show
    let (pad, h) = ((x1 - x0) * 0.25, y1 - y0);
    let (a, b) = (x0 - pad, x1 + pad);
    // a change this big between two samples is looked into: a jump, or
    // just steep (about 4 px of a few hundred)
    let big = h / 80.0;
    // far off the view is as good as at its edge, and keeps the geometry
    // small for the renderer
    let near = |y: f64| y.clamp(y0 - h * 4.0, y1 + h * 4.0);
    let curves = job
        .exprs
        .iter()
        .map(|f| {
            let mut runs: Vec<Vec<(f64, f64)>> = vec![Vec::new()];
            let mut prev: Option<(f64, f64)> = None;
            for i in 0..=job.n {
                let x = a + (b - a) * i as f64 / job.n as f64;
                let y = f.at(x);
                if !y.is_finite() {
                    if !runs.last().is_some_and(Vec::is_empty) {
                        runs.push(Vec::new());
                    }
                    prev = None;
                    continue;
                }
                if let Some(p) = prev
                    && (y - p.1).abs() > big
                    && let Some((l, r)) = jump(f, p, (x, y), big)
                {
                    // the run ends at the jump's near side, the next one
                    // starts at its far side
                    let run = runs.last_mut().unwrap();
                    run.push((l.0, near(l.1)));
                    runs.push(vec![(r.0, near(r.1))]);
                }
                runs.last_mut().unwrap().push((x, near(y)));
                prev = Some((x, y));
            }
            runs.retain(|r| r.len() > 1);
            runs
        })
        .collect();
    Samples {
        curves_gen: job.curves_gen,
        curves,
    }
}

/// Between two samples `a` and `b` whose values are far apart: a jump
/// (`step`, `fract`, `%`, an asymptote, a gap) or only a steep stretch.
/// Halving the interval toward the bigger change: a continuous curve's
/// change shrinks with it, a jump's stays. A jump answers its two sides.
#[allow(clippy::type_complexity)]
fn jump(f: &Expr, a: (f64, f64), b: (f64, f64), big: f64) -> Option<((f64, f64), (f64, f64))> {
    let (mut l, mut r) = (a, b);
    for _ in 0..48 {
        let mx = (l.0 + r.0) / 2.0;
        if mx <= l.0 || mx >= r.0 {
            break;
        }
        let my = f.at(mx);
        if !my.is_finite() {
            // a gap in it: break at the last values either side
            return Some((l, r));
        }
        if (my - l.1).abs() > (r.1 - my).abs() {
            r = (mx, my);
        } else {
            l = (mx, my);
        }
    }
    ((r.1 - l.1).abs() > big).then_some((l, r))
}

/// The worker: the newest job of those waiting, sampled, handed over and
/// the element repainted. Ends when the element drops its sender.
fn worker(jobs: Receiver<Job>, out: Arc<Mutex<Samples>>, remote: DocumentRemote, node: NodeId) {
    while let Ok(mut job) = jobs.recv() {
        while let Ok(newer) = jobs.try_recv() {
            job = newer;
        }
        let samples = sample(&job);
        *out.lock().unwrap() = samples;
        if !remote.post(move |doc: &mut Document| doc.request_paint(node)) {
            return;
        }
    }
}

struct Curve {
    text: String,
    expr: Arc<Expr>,
    // Independent of the curve's position in the legend and paint order.
    slot: usize,
}

/// The CSS the parts give, read each frame.
#[derive(Clone, Default)]
struct Look {
    grid: Color,
    axis: Color,
    curves: [Color; MAX_CURVES],
    label: Option<Rc<ComputedStyle>>,
}

pub struct PlotView {
    node: NodeId,
    curves: Vec<Curve>,
    curves_gen: u64,
    view: View,
    jobs: Sender<Job>,
    samples: Arc<Mutex<Samples>>,
    /// a job is due: the curves, the view or the size changed
    stale: bool,
    /// the content box the last job was for
    sampled_box: Option<Rect>,
    /// a pan in progress: where it started, and the view then
    drag: Option<(Point, View)>,
    /// the pointer's x on the plane, for the trace
    hover: Option<f64>,
    look: Look,
    /// the grid lines and their labels for the current view and box
    ticks: Ticks,
    /// the traced points and their values' labels, placed
    traces: Vec<Trace>,
}

/// A curve's point at the pointer's `x`, and where its value is shown.
#[derive(Clone, Debug, PartialEq)]
struct Trace {
    slot: usize,
    dot: Point,
    /// the label's box, its text inset by [`PILL_PAD`]
    pill: Rect,
    text: String,
}

/// A trace label's padding: across, down.
const PILL_PAD: (f32, f32) = (6.0, 3.0);
/// Its distance from its point.
const PILL_GAP: f32 = 9.0;

#[derive(Default)]
struct Ticks {
    /// screen x of vertical lines, screen y of horizontal ones
    xs: Vec<f32>,
    ys: Vec<f32>,
    /// the axes, if in view
    axis_x: Option<f32>,
    axis_y: Option<f32>,
    labels: Vec<(Point, String)>,
}

impl PlotView {
    pub fn new(node: NodeId, remote: DocumentRemote) -> PlotView {
        let (jobs, rx) = channel();
        let samples = Arc::new(Mutex::new(Samples::default()));
        let out = samples.clone();
        std::thread::Builder::new()
            .name("plot-sampler".into())
            .spawn(move || worker(rx, out, remote, node))
            .expect("a worker thread");
        PlotView {
            node,
            curves: Vec::new(),
            curves_gen: 0,
            view: View::HOME,
            jobs,
            samples,
            stale: true,
            sampled_box: None,
            drag: None,
            hover: None,
            look: Look::default(),
            ticks: Ticks::default(),
            traces: Vec::new(),
        }
    }

    /// Something changed: sample again on the next frame and repaint.
    fn changed(&mut self, ctx: &mut BehaviorCtx<'_>) {
        self.stale = true;
        ctx.request_paint_subtree(self.node);
    }

    fn zoom_at(&mut self, b: Rect, p: Point, factor: f64) {
        let scale = (self.view.scale * factor).clamp(1e-3, 1e7);
        let (x, y) = self.view.to_plane(b, p);
        // the point under the pointer stays there
        self.view = View {
            cx: x - (x - self.view.cx) * self.view.scale / scale,
            cy: y - (y - self.view.cy) * self.view.scale / scale,
            scale,
        };
    }
}

/// A step for grid lines at least `min` apart: 1, 2 or 5 times a power of
/// ten.
fn nice_step(min: f64) -> f64 {
    let p = 10f64.powf(min.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * p)
        .find(|s| *s >= min)
        .unwrap_or(10.0 * p)
}

/// A tick's label: no more digits than the step needs.
fn tick_label(v: f64, step: f64) -> String {
    if step >= 1e6 || step < 1e-4 {
        return format!("{v:e}");
    }
    let decimals = (-step.log10().floor()).max(0.0) as usize;
    let s = format!("{v:.decimals$}");
    if s.starts_with('-') && s[1..].chars().all(|c| c == '0' || c == '.') {
        return s[1..].to_owned();
    }
    s
}

fn text_run(style: &ComputedStyle, text: &str) -> TextRun {
    rwg_paint::text_run(style, text, None, 0)
}

impl Behavior for PlotView {
    fn wants_event(&self, ty: &EventType) -> bool {
        matches!(
            ty.kind(),
            Some(
                EventKind::Wheel
                    | EventKind::MouseDown
                    | EventKind::MouseMove
                    | EventKind::MouseUp
                    | EventKind::MouseLeave
            )
        )
    }

    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        let Some(b) = ctx.content_box(node) else {
            return;
        };
        let Some(m) = event.mouse().copied() else {
            return;
        };
        let p = ctx.document_point(node, m.pos);
        match event.kind() {
            Some(EventKind::Wheel) => {
                let dy = event.wheel().map_or(0.0, |w| w.delta_y) as f64;
                self.zoom_at(b, p, 2f64.powf(-dy / 500.0));
                event.prevent_default();
                self.changed(ctx);
            }
            Some(EventKind::MouseDown) if m.button == rwg::events::MouseButton::Left => {
                if m.detail >= 2 {
                    self.view = View::HOME;
                    self.drag = None;
                    return self.changed(ctx);
                }
                self.drag = Some((p, self.view));
                ctx.post(move |doc| {
                    doc.set_pointer_capture(node);
                });
            }
            Some(EventKind::MouseMove) => {
                if let Some((start, view)) = self.drag {
                    // the left button (`buttons::LEFT`) let go outside
                    if m.buttons & 1 == 0 {
                        self.drag = None;
                    } else {
                        self.view.cx = view.cx - (p.x - start.x) as f64 / view.scale;
                        self.view.cy = view.cy + (p.y - start.y) as f64 / view.scale;
                        self.hover = None;
                        return self.changed(ctx);
                    }
                }
                self.hover = Some(self.view.to_plane(b, p).0);
                ctx.request_paint_subtree(node);
            }
            Some(EventKind::MouseUp) => self.drag = None,
            Some(EventKind::MouseLeave) => {
                self.hover = None;
                ctx.request_paint_subtree(node);
            }
            _ => {}
        }
    }

    fn script_methods(&self) -> &'static [&'static str] {
        &["plot", "replot", "unplot", "clear", "home"]
    }

    fn script_properties(&self) -> &'static [rwg::ScriptProperty] {
        const P: &[rwg::ScriptProperty] = &[
            rwg::ScriptProperty::read_only("count"),
            rwg::ScriptProperty::read_only("curves"),
            rwg::ScriptProperty::read_only("curveClasses"),
        ];
        P
    }

    fn get_property(&mut self, _: NodeId, name: &str, _: &mut BehaviorCtx<'_>) -> Option<Value> {
        match name {
            "count" => Some(Value::Int(self.curves.len() as i32)),
            "curves" => Some(Value::Array(
                self.curves.iter().map(|c| Value::string(&c.text)).collect(),
            )),
            "curveClasses" => Some(Value::Array(
                self.curves
                    .iter()
                    .map(|c| Value::string(CURVE_CLASSES[c.slot]))
                    .collect(),
            )),
            _ => None,
        }
    }

    fn invoke(
        &mut self,
        _: NodeId,
        method: &str,
        args: &[Value],
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<Value, String>> {
        match method {
            "plot" => {
                let text = args.first().and_then(Value::as_str).unwrap_or("");
                let expr = match crate::with_session(|s| s.parse(text)) {
                    Ok(e) => e,
                    Err(e) => return Some(Err(e.to_string())),
                };
                let expr = Arc::new(expr);
                if let Some(curve) = self.curves.iter_mut().find(|c| c.text == text) {
                    curve.expr = expr;
                } else {
                    let replace = args.get(1).and_then(Value::as_str);
                    let slot = if let Some(i) = self
                        .curves
                        .iter()
                        .position(|c| Some(c.text.as_str()) == replace)
                    {
                        self.curves.remove(i).slot
                    } else if let Some(free) =
                        (0..MAX_CURVES).find(|&s| self.curves.iter().all(|c| c.slot != s))
                    {
                        free
                    } else {
                        return Some(Err("Choose a curve to replace".into()));
                    };
                    self.curves.push(Curve {
                        text: text.to_owned(),
                        expr,
                        slot,
                    });
                }
            }
            // the session's names changed: each curve as they are now; one
            // that no longer parses goes
            "replot" => {
                self.curves
                    .retain_mut(|c| match crate::with_session(|s| s.parse(&c.text)) {
                        Ok(e) => {
                            c.expr = Arc::new(e);
                            true
                        }
                        Err(_) => false,
                    });
            }
            "unplot" => {
                let text = args.first().and_then(Value::as_str).unwrap_or("");
                self.curves.retain(|c| c.text != text);
            }
            "clear" => self.curves.clear(),
            "home" => self.view = View::HOME,
            _ => return None,
        }
        self.curves_gen += 1;
        self.changed(ctx);
        Some(Ok(Value::Int(self.curves.len() as i32)))
    }

    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let Some(b) = ctx.content_box() else {
            return;
        };
        // the parts' CSS: a theme change repaints with the new colours
        let color = |ctx: &mut BehaviorFrameCtx<'_>, tag: &str, classes: &[&str]| {
            ctx.virtual_style(tag, classes)
                .map_or(Color::BLACK, |s| s.color)
        };
        let mut look = Look {
            grid: color(ctx, "grid", &[]),
            axis: color(ctx, "axis", &[]),
            curves: [Color::BLACK; MAX_CURVES],
            label: ctx.virtual_style("label", &[]),
        };
        for (i, class) in CURVE_CLASSES.iter().enumerate() {
            look.curves[i] = color(ctx, "curve", &[class]);
        }
        let restyled = look.grid != self.look.grid
            || look.axis != self.look.axis
            || look.curves != self.look.curves
            || !match (&look.label, &self.look.label) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
        self.look = look;

        if self.sampled_box != Some(b) {
            self.stale = true;
        }
        if self.stale {
            self.stale = false;
            self.sampled_box = Some(b);
            let _ = self.jobs.send(Job {
                curves_gen: self.curves_gen,
                exprs: self.curves.iter().map(|c| c.expr.clone()).collect(),
                range: self.view.range(b),
                n: (b.w as usize * 2).max(64),
            });
            self.ticks = self.layout_ticks(b, ctx);
            ctx.request_paint_subtree();
        } else if restyled {
            self.ticks = self.layout_ticks(b, ctx);
            ctx.request_paint_subtree();
        }
        // the trace follows the pointer, which repaints; place it for that
        self.traces = match &self.look.label {
            Some(style) if self.hover.is_some() => {
                let style = style.clone();
                let line = (style.font_size * 1.35).ceil();
                self.place_traces(b, line, |text| ctx.measure.label_width(text, &style))
            }
            _ => Vec::new(),
        };
    }

    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        let b = ctx.content_box;
        let t = &self.ticks;
        ctx.canvas.push_clip_rect(b, rwg::gfx::Corners::default());
        for &x in &t.xs {
            ctx.canvas
                .fill_rect(Rect::new(x.round(), b.y, 1.0, b.h), self.look.grid);
        }
        for &y in &t.ys {
            ctx.canvas
                .fill_rect(Rect::new(b.x, y.round(), b.w, 1.0), self.look.grid);
        }
        if let Some(x) = t.axis_x {
            ctx.canvas
                .fill_rect(Rect::new(x.round() - 0.5, b.y, 2.0, b.h), self.look.axis);
        }
        if let Some(y) = t.axis_y {
            ctx.canvas
                .fill_rect(Rect::new(b.x, y.round() - 0.5, b.w, 2.0), self.look.axis);
        }
        if let Some(style) = &self.look.label {
            for (p, text) in &t.labels {
                ctx.canvas.draw_text(*p, &text_run(style, text));
            }
        }

        // the curves, oldest underneath
        let stroke = Stroke::new(2.5).join(LineJoin::Round).cap(LineCap::Round);
        let samples = self.samples.lock().unwrap();
        if samples.curves_gen == self.curves_gen {
            for (curve, runs) in self.curves.iter().zip(&samples.curves) {
                let mut path = PathBuilder::new();
                for run in runs {
                    let mut pts = run.iter().map(|&(x, y)| self.view.to_screen(b, x, y));
                    if let Some(first) = pts.next() {
                        path.move_to(first);
                    }
                    for p in pts {
                        path.line_to(p);
                    }
                }
                ctx.canvas
                    .stroke_path(&path.build(), &stroke, self.look.curves[curve.slot]);
            }
        }
        drop(samples);

        // the trace: a guide at the pointer's x, each curve's point on it
        // and its value on a label beside it
        if let (Some(x), Some(style)) = (self.hover, &self.look.label) {
            let gx = self.view.to_screen(b, x, 0.0).x.round();
            let guide = Color {
                a: self.look.axis.a / 2,
                ..self.look.axis
            };
            ctx.canvas.fill_rect(Rect::new(gx, b.y, 1.0, b.h), guide);
            let bg = ctx.style.background_color;
            for t in &self.traces {
                let color = self.look.curves[t.slot];
                let dot = PathBuilder::new()
                    .arc(t.dot, 5.0, 0.0, std::f32::consts::TAU)
                    .close()
                    .build();
                ctx.canvas.fill_path(&dot, rwg::gfx::FillRule::NonZero, bg);
                ctx.canvas.stroke_path(&dot, &Stroke::new(2.5), color);
                let pill = rounded(t.pill, t.pill.h / 2.0);
                ctx.canvas
                    .fill_path(&pill, rwg::gfx::FillRule::NonZero, Color { a: 240, ..bg });
                ctx.canvas
                    .stroke_path(&pill, &Stroke::new(1.0), Color { a: 140, ..color });
                let mut run = text_run(style, &t.text);
                run.color = color;
                let at = Point::new(t.pill.x + PILL_PAD.0, t.pill.y + PILL_PAD.1);
                ctx.canvas.draw_text(at, &run);
            }
        }
        ctx.canvas.pop_clip();
    }
}

impl PlotView {
    /// The trace at the pointer's `x`: each curve's point in view, and a
    /// label for its value at one of the point's four corners - first the
    /// two the curve doesn't go through (left above and right below where
    /// it rises, right above and left below where it falls), then the
    /// others: the first inside the plot and clear of every curve, every
    /// point and the labels placed before it. With none clear, the first,
    /// moved inside. `line` is a line of text's height; `width` measures a
    /// text.
    fn place_traces(&self, b: Rect, line: f32, mut width: impl FnMut(&str) -> f32) -> Vec<Trace> {
        let Some(x) = self.hover else {
            return Vec::new();
        };
        let inner = b.deflate(rwg::Edges::all(4.0));
        let dots: Vec<(usize, f64, Point)> = self
            .curves
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let y = c.expr.at(x);
                let p = self.view.to_screen(b, x, y);
                (y.is_finite() && b.contains(p)).then_some((i, y, p))
            })
            .collect();
        let mut out: Vec<Trace> = Vec::new();
        for &(i, y, p) in &dots {
            let text = format!("({}, {})", short(x), short(y));
            let (w, h) = (width(&text) + 2.0 * PILL_PAD.0, line + 2.0 * PILL_PAD.1);
            let (left, right) = (p.x - PILL_GAP - w, p.x + PILL_GAP);
            let (above, below) = (p.y - PILL_GAP - h, p.y + PILL_GAP);
            let (mid_x, mid_y) = (p.x - w / 2.0, p.y - h / 2.0);
            // a place past an edge moves inside
            let at = |x: f32, y: f32| {
                Rect::new(
                    x.clamp(inner.x, (inner.right() - w).max(inner.x)),
                    y.clamp(inner.y, (inner.bottom() - h).max(inner.y)),
                    w,
                    h,
                )
            };
            // on screen, up is less: rising to the right goes up
            let dx = 2.0 / self.view.scale;
            let ahead = self.curves[i].expr.at(x + dx);
            let rising = ahead.is_finite() && self.view.to_screen(b, x + dx, ahead).y < p.y;
            let corners = if rising {
                [
                    at(left, above),
                    at(right, below),
                    at(right, above),
                    at(left, below),
                ]
            } else {
                [
                    at(right, above),
                    at(left, below),
                    at(left, above),
                    at(right, below),
                ]
            };
            let sides = [
                at(left, mid_y),
                at(right, mid_y),
                at(mid_x, above),
                at(mid_x, below),
            ];
            // what's in the way: a curve (each time it comes near), a
            // point, a label placed before
            let cost = |r: &Rect| {
                let r = *r;
                // (a line is 2.5 px wide: 6 px leaves air)
                self.curve_hits(b, r, 6.0)
                    + dots
                        .iter()
                        .filter(|(_, _, d)| r.inflate(rwg::Edges::all(6.0)).contains(*d))
                        .count()
                        * 100
                    + out.iter().filter(|t| t.pill.intersects(r)).count() * 100
            };
            let mut pill = corners[0];
            let mut best = usize::MAX;
            for r in corners.into_iter().chain(sides) {
                let c = cost(&r);
                if c < best {
                    (pill, best) = (r, c);
                }
                if c == 0 {
                    break;
                }
            }
            out.push(Trace {
                slot: self.curves[i].slot,
                dot: p,
                pill,
                text,
            });
        }
        out
    }

    /// How often the curves come through `r` or within `margin` px of it:
    /// each curve sampled across that width, a sample inside and a
    /// crossing between two samples counted; 0 is clear.
    fn curve_hits(&self, b: Rect, r: Rect, margin: f32) -> usize {
        const N: usize = 20;
        let r = r.inflate(rwg::Edges::all(margin));
        self.curves
            .iter()
            .map(|c| {
                // -1 above `r`, 0 in its rows, 1 below; None where no value
                let mut prev: Option<i8> = None;
                (0..=N)
                    .filter(|&k| {
                        let sx = r.x + r.w * k as f32 / N as f32;
                        let x = self.view.to_plane(b, Point::new(sx, 0.0)).0;
                        let y = c.expr.at(x);
                        if !y.is_finite() {
                            prev = None;
                            return false;
                        }
                        let sy = self.view.to_screen(b, x, y).y;
                        let side: i8 = if sy < r.y {
                            -1
                        } else if sy > r.bottom() {
                            1
                        } else {
                            0
                        };
                        let hit = side == 0 || prev.is_some_and(|p| p == -side);
                        prev = Some(side);
                        hit
                    })
                    .count()
            })
            .sum()
    }

    fn layout_ticks(&self, b: Rect, ctx: &mut BehaviorFrameCtx<'_>) -> Ticks {
        let mut t = Ticks::default();
        let step = nice_step(GRID_PX / self.view.scale);
        let (x0, x1, y0, y1) = self.view.range(b);
        let origin = self.view.to_screen(b, 0.0, 0.0);
        let inside = |v: f32, lo: f32, len: f32| (v >= lo && v <= lo + len).then_some(v);
        t.axis_x = inside(origin.x, b.x, b.w);
        t.axis_y = inside(origin.y, b.y, b.h);
        // labels sit by the axis, or along the edge it's off
        let fs = self.look.label.as_ref().map_or(12.0, |s| s.font_size);
        let label_y = origin.y.clamp(b.y + 4.0, b.bottom() - fs - 8.0) + 4.0;
        let label_x = origin.x.clamp(b.x + 4.0, b.right() - 4.0);
        let mut k = (x0 / step).ceil();
        while k * step <= x1 {
            let v = k * step;
            let sx = self.view.to_screen(b, v, 0.0).x;
            t.xs.push(sx);
            if k != 0.0 {
                t.labels
                    .push((Point::new(sx + 4.0, label_y), tick_label(v, step)));
            }
            k += 1.0;
        }
        let mut k = (y0 / step).ceil();
        while k * step <= y1 {
            let v = k * step;
            let sy = self.view.to_screen(b, 0.0, v).y;
            t.ys.push(sy);
            if k != 0.0 {
                let text = tick_label(v, step);
                // right of the axis; at the right edge, right-aligned
                let w = self
                    .look
                    .label
                    .as_ref()
                    .map_or(0.0, |s| ctx.measure.label_width(&text, s));
                let x = if label_x + 6.0 + w > b.right() - 4.0 {
                    label_x - w - 6.0
                } else {
                    label_x + 6.0
                };
                t.labels.push((Point::new(x, sy - fs - 4.0), text));
            }
            k += 1.0;
        }
        t
    }
}

/// `r` with its corners rounded to `radius`.
fn rounded(r: Rect, radius: f32) -> rwg::gfx::Path {
    use std::f32::consts::{FRAC_PI_2, PI};
    let k = radius.min(r.w / 2.0).min(r.h / 2.0);
    let mut p = PathBuilder::new();
    p.arc(Point::new(r.x + k, r.y + k), k, PI, FRAC_PI_2)
        .arc(Point::new(r.right() - k, r.y + k), k, -FRAC_PI_2, FRAC_PI_2)
        .arc(Point::new(r.right() - k, r.bottom() - k), k, 0.0, FRAC_PI_2)
        .arc(Point::new(r.x + k, r.bottom() - k), k, FRAC_PI_2, FRAC_PI_2)
        .close();
    p.build()
}

/// A trace value: four significant digits.
fn short(v: f64) -> String {
    let a = v.abs();
    if a != 0.0 && !(1e-3..1e5).contains(&a) {
        return format!("{v:.2e}");
    }
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// One curve in an Art thumbnail. The presets have fixed formulas and
/// ranges, so each path can be kept until its box changes. No plot worker,
/// axes, or pointer handling are needed in the menu.
#[derive(Default)]
struct Preview {
    path: Option<(Rect, rwg::gfx::Path)>,
}

impl Behavior for Preview {
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let Some(b) = ctx.content_box() else { return };
        if b.w <= 0.0 || b.h <= 0.0 || self.path.as_ref().is_some_and(|(bounds, _)| *bounds == b) {
            return;
        }
        let attr = |name| ctx.dom().get_attribute(ctx.node, name).unwrap_or_default();
        let Ok(expr) = Expr::parse(attr("data-expr")) else {
            return;
        };
        let radius = attr("data-range").parse::<f64>().unwrap_or(6.5);
        let center = attr("data-center").parse::<f64>().unwrap_or(0.0);
        let scale = attr("data-height").parse::<f64>().unwrap_or(4.0);
        let mut path = PathBuilder::new();
        let mut drawing = false;
        let steps = (b.w * 2.0).ceil() as usize;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let y = expr.at((2.0 * t - 1.0) * radius);
            if !y.is_finite() {
                drawing = false;
                continue;
            }
            let p = Point::new(
                b.x + b.w * t as f32,
                b.center().y - b.h * ((y - center) / (2.0 * scale)) as f32,
            );
            if drawing {
                path.line_to(p);
            } else {
                path.move_to(p);
                drawing = true;
            }
        }
        self.path = Some((b, path.build()));
        ctx.request_paint_subtree();
    }

    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        if let Some((b, path)) = &self.path {
            ctx.canvas.push_clip_rect(*b, rwg::gfx::Corners::default());
            ctx.canvas.stroke_path(
                path,
                &Stroke::new(1.6).join(LineJoin::Round),
                ctx.style.color,
            );
            ctx.canvas.pop_clip();
        }
    }
}

/// Registers the interactive graph and the static Art curves.
pub fn install(document: &mut Document) {
    let remote = document.remote();
    document.register_behavior("plot-view", move |node| PlotView::new(node, remote.clone()));
    document.register_behavior("plot-preview", |_| Preview::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_steps_are_one_two_five() {
        assert_eq!(nice_step(0.7), 1.0);
        assert_eq!(nice_step(1.5), 2.0);
        assert_eq!(nice_step(3.0), 5.0);
        assert_eq!(nice_step(6.0), 10.0);
        assert!((nice_step(0.03) - 0.05).abs() < 1e-12);
    }

    #[test]
    fn tick_labels_carry_the_steps_digits() {
        assert_eq!(tick_label(2.0, 1.0), "2");
        assert_eq!(tick_label(0.5, 0.5), "0.5");
        assert_eq!(tick_label(-0.25, 0.05), "-0.25");
        assert_eq!(tick_label(-0.0001, 0.05), "0.00");
    }

    #[test]
    fn samples_break_at_gaps_and_asymptotes() {
        let job = |text: &str| Job {
            curves_gen: 1,
            exprs: vec![Arc::new(Expr::parse(text).unwrap())],
            range: (-4.0, 4.0, -3.0, 3.0),
            n: 400,
        };
        // a line: one run
        assert_eq!(sample(&job("2x+1")).curves[0].len(), 1);
        // 1/x: two runs, one each side of 0
        let runs = &sample(&job("1/x")).curves[0];
        assert_eq!(runs.len(), 2, "{}", runs.len());
        assert!(runs[0].iter().all(|p| p.0 < 0.0));
        assert!(runs[1].iter().all(|p| p.0 > 0.0));
        // sqrt: none left of 0
        let runs = &sample(&job("sqrt(x)")).curves[0];
        assert!(runs.iter().flatten().all(|p| p.0 >= 0.0));
        // far values are clamped near the view
        let runs = &sample(&job("x^9")).curves[0];
        assert!(runs.iter().flatten().all(|p| p.1.abs() <= 3.0 + 6.0 * 4.0));
        // steep but continuous: one run
        assert_eq!(sample(&job("x^9")).curves[0].len(), 1);
        assert_eq!(sample(&job("20x")).curves[0].len(), 1);
        // jumps break it, their sides exact: step at 0, fract at each whole x
        let runs = &sample(&job("step(0, x)")).curves[0];
        assert_eq!(runs.len(), 2);
        let (end, start) = (runs[0].last().unwrap(), runs[1][0]);
        assert!(end.0 < 0.0 && end.0 > -1e-9 && end.1 == 0.0, "{end:?}");
        assert!(
            start.0 >= 0.0 && start.0 < 1e-9 && start.1 == 1.0,
            "{start:?}"
        );
        // fract over -6..6 (the range and a quarter past each side): 12 jumps
        assert_eq!(sample(&job("fract(x)")).curves[0].len(), 13);
        assert_eq!(sample(&job("x % 2")).curves[0].len(), 7);
    }

    fn view_of(curves: &[&str]) -> PlotView {
        let (tx, _rx) = channel();
        PlotView {
            node: NodeId::default(),
            curves: curves
                .iter()
                .enumerate()
                .map(|(slot, t)| Curve {
                    slot,
                    text: t.to_string(),
                    expr: Arc::new(Expr::parse(t).unwrap()),
                })
                .collect(),
            curves_gen: 0,
            view: View::HOME,
            jobs: tx,
            samples: Arc::default(),
            stale: false,
            sampled_box: None,
            drag: None,
            hover: None,
            look: Look::default(),
            ticks: Ticks::default(),
            traces: Vec::new(),
        }
    }

    /// A trace label sits off its curve, inside the plot, on the side the
    /// curve leaves free; at the edge it turns to the other side.
    #[test]
    fn a_trace_label_keeps_off_the_line() {
        let b = Rect::new(0.0, 0.0, 500.0, 300.0);
        let width = |t: &str| t.len() as f32 * 7.0;
        for (curve, xs) in [
            ("x*x/4-2", [0.845, -3.0, 4.6, 0.0]),
            ("sin(x)", [0.5, 2.0, -6.0, 6.1]),
            ("2x+1", [-1.0, 0.0, 1.0, 1.3]),
        ] {
            let mut v = view_of(&[curve]);
            for x in xs {
                v.hover = Some(x);
                let t = v.place_traces(b, 15.0, width);
                assert_eq!(t.len(), 1, "{curve} at {x}");
                let pill = t[0].pill;
                // never on the line (half its width); off it by 6 px where
                // there's room
                assert_eq!(v.curve_hits(b, pill, 1.25), 0, "{curve} at {x}: {pill:?}");
                assert!(
                    pill.x >= 4.0 && pill.right() <= 496.0,
                    "{curve} at {x}: {pill:?}"
                );
                assert!(
                    pill.y >= 4.0 && pill.bottom() <= 296.0,
                    "{curve} at {x}: {pill:?}"
                );
            }
        }
        // rising: left above, while there's room
        let mut v = view_of(&["2x+1"]);
        v.hover = Some(0.0);
        let t = &v.place_traces(b, 15.0, width)[0];
        assert!(
            t.pill.right() < t.dot.x && t.pill.bottom() < t.dot.y,
            "{t:?}"
        );
        // two curves' labels don't overlap
        let mut v = view_of(&["x", "x+0.3"]);
        v.hover = Some(1.0);
        let t = v.place_traces(b, 15.0, width);
        assert_eq!(t.len(), 2);
        assert!(!t[0].pill.intersects(t[1].pill), "{t:?}");
    }

    #[test]
    fn trace_keeps_its_colour_when_an_earlier_curve_leaves() {
        let mut v = view_of(&["x", "2x", "3x"]);
        v.curves.drain(..2);
        v.hover = Some(0.5);
        let traces = v.place_traces(Rect::new(0.0, 0.0, 500.0, 300.0), 15.0, |_| 60.0);
        assert_eq!(traces[0].slot, 2);
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let (tx, _rx) = channel();
        let mut v = PlotView {
            node: NodeId::default(),
            curves: Vec::new(),
            curves_gen: 0,
            view: View::HOME,
            jobs: tx,
            samples: Arc::default(),
            stale: false,
            sampled_box: None,
            drag: None,
            hover: None,
            look: Look::default(),
            ticks: Ticks::default(),
            traces: Vec::new(),
        };
        let b = Rect::new(0.0, 0.0, 400.0, 300.0);
        let p = Point::new(300.0, 50.0);
        let before = v.view.to_plane(b, p);
        v.zoom_at(b, p, 2.0);
        let after = v.view.to_plane(b, p);
        assert!((before.0 - after.0).abs() < 1e-9 && (before.1 - after.1).abs() < 1e-9);
        assert_eq!(v.view.scale, HOME_SCALE * 2.0);
    }

    #[test]
    fn trace_values() {
        assert_eq!(short(1.0), "1");
        assert_eq!(short(-0.0001), "-1.00e-4");
        assert_eq!(short(1.23456), "1.235");
        assert_eq!(short(-0.0004), "-4.00e-4");
        assert_eq!(short(0.0), "0");
    }
}
