//! `rwg-gfx` - the drawing seam between the engine and a platform backend.
//!
//! The engine's paint code targets the [`Canvas`] trait only. Two impls:
//! * [`RecordingCanvas`] - captures a [`DisplayList`] for tests / debugging /
//!   replay (in-tree here). `rwg-engine` keeps its output between frames.
//! * `rwg-win::render::Renderer` - Direct2D (the reference backend).
//!
//! **Incremental repaint** (ADR-0028): `RecordingCanvas::enter_node` /
//! `leave_node` (default-no-op `Canvas` methods) bracket each box so the
//! `DisplayList` records a [`NodeSpan`] per box - a contiguous, balanced
//! command range. [`DisplayList::splice_subtree`] replaces one span's commands
//! in place, letting the engine re-emit only the box that changed on a
//! paint-only update.
//!
//! Coordinates are engine px in the surface's own space; the backend applies
//! DPI scale. Colours are straight-alpha sRGB ([`rwg_value::Color`]).

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![forbid(unsafe_code)]
// `box_shadow` genuinely needs its rect/corners/color/offset/blur/spread/inset
// parameters; a struct wrapper would just move the noise.
#![allow(clippy::too_many_arguments)]

use rwg_geom::{Affine, Edges, Point, Rect};
use rwg_value::Color;

mod path;
mod uploads;
pub use path::{FillRule, LineCap, LineJoin, Path, PathBuilder, PathEl, Stroke};
#[doc(hidden)]
pub use uploads::ImageUploads;
mod border;
pub use border::{BorderStyle, paint_styled_border};

/// Four corner radii in px (x==y; elliptical corners not modelled in v1).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Corners {
    pub tl: f32,
    pub tr: f32,
    pub br: f32,
    pub bl: f32,
}

impl Corners {
    pub const ZERO: Corners = Corners {
        tl: 0.0,
        tr: 0.0,
        br: 0.0,
        bl: 0.0,
    };
    pub fn is_zero(self) -> bool {
        self.tl == 0.0 && self.tr == 0.0 && self.br == 0.0 && self.bl == 0.0
    }
    pub fn uniform(r: f32) -> Self {
        Corners {
            tl: r,
            tr: r,
            br: r,
            bl: r,
        }
    }
    /// clamp so opposite radii on a side don't exceed its length
    pub fn clamped_to(self, rc: Rect) -> Corners {
        let max = (rc.w.min(rc.h) * 0.5).max(0.0);
        Corners {
            tl: self.tl.clamp(0.0, max),
            tr: self.tr.clamp(0.0, max),
            br: self.br.clamp(0.0, max),
            bl: self.bl.clamp(0.0, max),
        }
    }
}

/// Per-side border paint parameters.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct BorderSpec {
    pub widths: Edges,
    pub color_top: Color,
    pub color_right: Color,
    pub color_bottom: Color,
    pub color_left: Color,
    /// Top, right, bottom, left. Native callers default to solid.
    pub styles: [BorderStyle; 4],
}

impl BorderSpec {
    pub fn is_empty(&self) -> bool {
        self.widths.top <= 0.0
            && self.widths.right <= 0.0
            && self.widths.bottom <= 0.0
            && self.widths.left <= 0.0
    }
}

/// A text run to paint. In v1 the string is unshaped; the backend shapes it
/// (DirectWrite). `rwg-text` will later hand over shaped glyphs instead.
///
/// `text` / `font_family` are `Arc<str>` so `DisplayList::replay` and the
/// recorder can copy a `TextRun` for the cost of two refcount bumps.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub text: std::sync::Arc<str>,
    pub font_family: std::sync::Arc<str>,
    pub font_size: f32,
    pub font_weight: u16,
    pub italic: bool,
    pub color: Color,
    pub letter_spacing: f32,
    /// max line width for wrapping; `None` = single line
    pub wrap_width: Option<f32>,
    /// 0=start,1=center,2=end,3=justify - matches paint's TextAlign order
    pub align: u8,
    pub line_height: f32,
    /// underline / line-through hints
    pub underline: bool,
    pub line_through: bool,
}

/// A decoded raster image: straight-alpha RGBA8, row-major,
/// `width * height * 4` bytes. Backend- and format-agnostic - produced from
/// resource bytes by `rwg-image` (ADR-0041 follow-up), regardless of whether
/// the source was a PNG, JPEG, etc.
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for DecodedImage {
    // hand-written so `RWG_WIN_DEBUG=1`'s per-frame `DrawCmd` dump doesn't
    // spew `width * height * 4` raw bytes per image.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecodedImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("rgba", &format!("[{} bytes]", self.rgba.len()))
            .finish()
    }
}

/// Cheap-to-clone handle to a [`DecodedImage`], compared by identity (like
/// [`FontFace`]). The backend uploads its GPU/device resource once per
/// distinct `Arc` (pointer-keyed cache) rather than once per paint - the same
/// handle is handed back on every repaint the image participates in.
#[derive(Clone, Debug)]
pub struct ImageHandle(pub std::sync::Arc<DecodedImage>);

impl PartialEq for ImageHandle {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

// ---------------------------------------------------------------------------
// Gradients (`background-image: linear-gradient()` / `radial-gradient()`)
// ---------------------------------------------------------------------------

/// One color stop. `offset` is 0..1 along the gradient (already resolved from
/// the CSS percentage - including CSS's own "auto-space stops with no
/// explicit position" algorithm, `rwg-paint`'s job, not this type's).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GradientStop {
    pub offset: f32,
    pub color: Color,
}

/// A resolved `background-image` gradient. Carries CSS-domain parameters
/// (an angle, a stop list) rather than pre-computed geometry - the backend
/// turns them into actual start/end points or a circle once it has the
/// final box rect, the same division of labor `Corners::uniform` /
/// `corners_of` already draw between "what the style says" and "where the
/// box ended up".
///
#[derive(Clone, PartialEq, Debug)]
pub enum Gradient {
    /// `angle_deg`: 0 = to top, 90 = to right, 180 = to bottom (CSS's own
    /// default direction when none is given), 270 = to left; clockwise.
    /// `corner`, when set, overrides it: toward a corner, at an angle the
    /// box's shape decides ([`Gradient::linear_angle`]).
    Linear {
        angle_deg: f32,
        corner: Option<ToCorner>,
        stops: Vec<GradientStop>,
    },
    /// CSS's `radial-gradient(<shape> <size> at <center>, ...)` (ADR-0234);
    /// [`Radial::geometry`] places it in a box. Boxed: a display list's
    /// commands are as big as their biggest, and most aren't gradients.
    Radial(Box<Radial>),
}

/// `linear-gradient(to <corner>)`: which corner (ADR-0236).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ToCorner {
    pub right: bool,
    pub bottom: bool,
}

impl Gradient {
    /// A linear gradient's angle in `rect` (clockwise from "to top"): its
    /// own, or toward `corner` - CSS Images' "magic corners": the gradient
    /// line is at right angles to the diagonal between the two other
    /// corners, so the corner itself gets the last stop's colour and the
    /// other two the middle's.
    pub fn linear_angle(angle_deg: f32, corner: Option<ToCorner>, rect: Rect) -> f32 {
        let Some(c) = corner else {
            return angle_deg;
        };
        let a = rect.h.atan2(rect.w).to_degrees();
        match (c.right, c.bottom) {
            (true, false) => a,
            (true, true) => 180.0 - a,
            (false, true) => 180.0 + a,
            (false, false) => 360.0 - a,
        }
    }
}

/// A length a gradient resolves against its box: px, or a fraction of the
/// box's width (an x) or height (a y).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BoxLength {
    Px(f32),
    Fraction(f32),
}

impl BoxLength {
    fn resolve(self, of: f32) -> f32 {
        match self {
            BoxLength::Px(v) => v,
            BoxLength::Fraction(f) => f * of,
        }
    }
}

/// How far a radial gradient's ending shape reaches: to the closest or
/// farthest side or corner of the box, or a given size.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RadialSize {
    ClosestSide,
    ClosestCorner,
    FarthestSide,
    FarthestCorner,
    /// a circle's radius
    Radius(f32),
    /// an ellipse's horizontal and vertical radii
    Radii(BoxLength, BoxLength),
}

/// A `radial-gradient()`: its ending shape, a circle or an ellipse, how
/// big, where its centre is, and its stops.
#[derive(Clone, PartialEq, Debug)]
pub struct Radial {
    pub circle: bool,
    pub size: RadialSize,
    /// from the box's left and top edges
    pub center: (BoxLength, BoxLength),
    pub stops: Vec<GradientStop>,
}

impl Radial {
    /// CSS's default shape: `ellipse farthest-corner at center`.
    pub fn new(stops: Vec<GradientStop>) -> Radial {
        Radial {
            circle: false,
            size: RadialSize::FarthestCorner,
            center: (BoxLength::Fraction(0.5), BoxLength::Fraction(0.5)),
            stops,
        }
    }

    /// Its centre and its horizontal and vertical radii in `rect`, as CSS
    /// Images places them. An ellipse sized to a corner keeps the aspect
    /// ratio it has sized to the matching side, and passes through the
    /// corner.
    pub fn geometry(&self, rect: Rect) -> (Point, f32, f32) {
        let cx = self.center.0.resolve(rect.w);
        let cy = self.center.1.resolve(rect.h);
        let center = Point::new(rect.x + cx, rect.y + cy);
        // distances to the left / right and top / bottom sides
        let (dx0, dx1) = ((cx).abs(), (rect.w - cx).abs());
        let (dy0, dy1) = ((cy).abs(), (rect.h - cy).abs());
        let side = |far: bool| {
            let pick = |a: f32, b: f32| if far { a.max(b) } else { a.min(b) };
            (pick(dx0, dx1), pick(dy0, dy1))
        };
        let corner = |far: bool| {
            // the corner itself, by its distance from the centre
            let corners = [(dx0, dy0), (dx1, dy0), (dx0, dy1), (dx1, dy1)];
            let d = |&(x, y): &(f32, f32)| x.hypot(y);
            let it = corners.iter();
            *if far {
                it.max_by(|a, b| d(a).total_cmp(&d(b)))
            } else {
                it.min_by(|a, b| d(a).total_cmp(&d(b)))
            }
            .unwrap_or(&(0.0, 0.0))
        };
        let (rx, ry) = match self.size {
            RadialSize::Radius(r) => (r, r),
            RadialSize::Radii(x, y) => (x.resolve(rect.w), y.resolve(rect.h)),
            RadialSize::ClosestSide | RadialSize::FarthestSide => {
                let (sx, sy) = side(self.size == RadialSize::FarthestSide);
                if self.circle {
                    let r = if self.size == RadialSize::FarthestSide {
                        sx.max(sy)
                    } else {
                        sx.min(sy)
                    };
                    (r, r)
                } else {
                    (sx, sy)
                }
            }
            RadialSize::ClosestCorner | RadialSize::FarthestCorner => {
                let far = self.size == RadialSize::FarthestCorner;
                let (kx, ky) = corner(far);
                if self.circle {
                    let r = kx.hypot(ky);
                    (r, r)
                } else {
                    // the side-sized ellipse's aspect ratio, through the corner
                    let (sx, sy) = side(far);
                    if sx <= 0.0 || sy <= 0.0 {
                        (0.0, 0.0)
                    } else {
                        let ratio = sx / sy;
                        let ry = ((kx / ratio).powi(2) + ky.powi(2)).sqrt();
                        (ry * ratio, ry)
                    }
                }
            }
        };
        (center, rx.max(0.0), ry.max(0.0))
    }
}

// ---------------------------------------------------------------------------
// Text decoration lines (ADR-0048)
// ---------------------------------------------------------------------------

/// `text-decoration-style`: how a decoration line is stroked, independent of
/// its colour/thickness/position. `Dotted`/`Dashed`/`Wavy` are real D2D
/// stroke geometry (a dashed `ID2D1StrokeStyle` / a bezier path) in
/// `rwg-win`, not a rect approximation.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LineStyle {
    #[default]
    Solid,
    Double,
    Dotted,
    Dashed,
    Wavy,
}

/// One resolved `text-decoration` line (underline / overline / line-through) -
/// `rwg-paint` emits one per active line, already resolved to a horizontal
/// segment (text never runs vertically in this engine) so the backend never
/// has to touch style/cascade logic (ADR-0048).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DecorationLine {
    /// left endpoint, on the line's own **centre** (a stroke, not a rect's
    /// top edge) - `p0.y == p1.y` always, since text is always horizontal
    pub p0: Point,
    pub p1: Point,
    pub thickness: f32,
    pub color: Color,
    pub style: LineStyle,
    /// rwg extension, not CSS (`text-decoration-wavy-amplitude`, ADR-0049):
    /// wave peak height in px, only meaningful when `style` is `Wavy`.
    /// `None` = the backend's own thickness-derived default.
    pub wave_amplitude: Option<f32>,
    /// rwg extension, not CSS (`text-decoration-wavy-wavelength`, ADR-0049):
    /// full wave period in px, only meaningful when `style` is `Wavy`.
    /// `None` = the backend's own thickness-derived default.
    pub wave_wavelength: Option<f32>,
}

// ---------------------------------------------------------------------------
// Glyph runs (ADR-0040)
// ---------------------------------------------------------------------------

/// One positioned glyph from a shaping pass. `advance` / `dx` / `dy` are px in
/// the run's own left-to-right pen space; `cluster` is the byte offset of the
/// source grapheme in the run text (paint ignores it - `rwg-layout` slices
/// fragments on it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub id: u16,
    pub advance: f32,
    pub dx: f32,
    pub dy: f32,
    pub cluster: u32,
}

/// A backend-owned font-face handle (an `IDWriteFontFace` on Windows). This
/// crate and `rwg-layout` only store and `Arc`-clone it; the paint backend
/// downcasts. Compared by pointer identity.
#[derive(Clone)]
pub struct FontFace(pub std::sync::Arc<dyn std::any::Any>);

impl PartialEq for FontFace {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}
impl std::fmt::Debug for FontFace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FontFace(..)")
    }
}

/// A maximal same-face segment of a shaped line - the unit `DrawGlyphRun` takes.
/// DirectWrite splits a styled line into one of these per font-fallback / bidi
/// segment (usually just one).
#[derive(Clone, Debug)]
pub struct GlyphRun {
    pub face: FontFace,
    /// em size in px (the shaped `font-size`)
    pub em: f32,
    pub glyphs: Vec<Glyph>,
}

impl PartialEq for GlyphRun {
    fn eq(&self, other: &Self) -> bool {
        self.face == other.face
            && self.em.to_bits() == other.em.to_bits()
            && self.glyphs == other.glyphs
    }
}

impl GlyphRun {
    /// Sum of the run's glyph advances (its pen width).
    pub fn width(&self) -> f32 {
        self.glyphs.iter().map(|g| g.advance).sum()
    }
}

/// Immediate-mode 2D drawing target.
///
/// Clip / layer / transform calls nest; every push must be balanced by a pop
/// before the frame ends. Backends may assume that.
pub trait Canvas {
    /// Mark authored box backgrounds (ADR-0294). Immediate targets need no
    /// special handling; recorders preserve the role for native caption replay.
    /// Scopes may nest and must be balanced, independently of clip/transform.
    fn begin_background(&mut self) {}
    /// End the matching [`Canvas::begin_background`] scope.
    fn end_background(&mut self) {}

    /// current surface size in engine px
    fn size(&self) -> rwg_geom::Size;

    fn fill_rect(&mut self, rect: Rect, color: Color);
    fn fill_round_rect(&mut self, rect: Rect, corners: Corners, color: Color);

    /// `background-image: linear-gradient()` / `radial-gradient()`. `rect`
    /// is the border box (matching `background-image: url()`'s own default
    /// origin, ADR-0042); `corners`, as with `fill_round_rect`, is zero for
    /// a plain rect.
    fn fill_gradient(&mut self, rect: Rect, corners: Corners, gradient: &Gradient);

    /// Paint a (possibly rounded) border just inside `outer`.
    fn stroke_border(&mut self, outer: Rect, corners: Corners, border: &BorderSpec);

    /// Fill `path` (ADR-0273); an open subpath is closed for it.
    fn fill_path(&mut self, path: &Path, rule: FillRule, color: Color);

    /// Stroke `path`'s outline (ADR-0273), centred on it.
    fn stroke_path(&mut self, path: &Path, stroke: &Stroke, color: Color);

    /// Drop shadow / box-shadow (outset). `spread` grows the shape,
    /// `blur` is the gaussian radius, `offset` shifts it.
    fn box_shadow(
        &mut self,
        rect: Rect,
        corners: Corners,
        color: Color,
        offset: Point,
        blur: f32,
        spread: f32,
        inset: bool,
    );

    fn draw_text(&mut self, origin: Point, run: &TextRun);

    /// Paint pre-shaped glyph runs (ADR-0040). `origin` is the **baseline**
    /// left point; runs are laid left to right from there. Backends that can't
    /// render glyph runs may ignore this (default no-op) - `rwg-paint` only
    /// emits it when a real shaper produced the glyphs.
    fn draw_glyphs(&mut self, _origin: Point, _runs: &[GlyphRun], _color: Color) {}

    /// Conservative ink bounds in local coordinates for clipped replay.
    /// Return None to draw the runs unconditionally when bounds are unknown.
    fn glyph_bounds(&self, _origin: Point, _runs: &[GlyphRun]) -> Option<Rect> {
        None
    }

    /// `text-decoration`'s underline / overline / line-through (ADR-0048),
    /// pre-resolved to one straight segment. Always emitted alongside
    /// `draw_glyphs` for a decorated run - never as part of `draw_text`,
    /// whose own string-paint fallback still renders its `TextRun::{
    /// underline,line_through}` flags natively.
    fn draw_decoration_line(&mut self, line: DecorationLine);

    /// `tile`: `true` tiles the image at its native size from `dst`'s
    /// top-left (`background-image`'s default `repeat`/`0 0`); `false`
    /// stretches it to exactly fill `dst` (`<img>`'s default `object-fit:
    /// fill`). Neither mode implements `background-size`/`object-fit`'s
    /// other keywords yet (ADR-0042).
    fn draw_image(&mut self, dst: Rect, image: ImageHandle, opacity: f32, tile: bool);

    fn push_clip_rect(&mut self, rect: Rect, corners: Corners);
    fn pop_clip(&mut self);

    fn push_opacity(&mut self, opacity: f32);
    fn pop_opacity(&mut self);

    fn push_transform(&mut self, m: Affine);
    fn pop_transform(&mut self);

    /// A box that shows a system material (CSS `material`, ADR-0271): what
    /// was painted under `rect` (its border box, rounded by `corners`) is
    /// cleared to transparent here, for the material behind the window to
    /// show; what comes after (the box's own background as a tint, its
    /// content) paints over it. `names` are the page's, space-separated -
    /// the host picks its own (ADR-0270). A backend without materials
    /// ignores it: the box is painted as without (the default).
    fn material(&mut self, _rect: Rect, _corners: Corners, _names: &str) {}

    /// Mark the start / end of one box's commands so the recorder can build
    /// [`NodeSpan`]s for incremental repaint. Non-recording backends ignore
    /// these (default no-ops).
    fn enter_node(&mut self, _owner: u64) {}
    fn leave_node(&mut self) {}
}

impl DrawCmd {
    /// Whether this command belongs to an authored box background.
    pub fn is_background(&self) -> bool {
        matches!(
            self,
            DrawCmd::BackgroundRect { .. }
                | DrawCmd::BackgroundRoundRect { .. }
                | DrawCmd::BackgroundGradient { .. }
                | DrawCmd::BackgroundImage { .. }
                | DrawCmd::BackgroundShadow { .. }
                | DrawCmd::BackgroundMaterial { .. }
        )
    }

    fn is_push(&self) -> bool {
        matches!(
            self,
            DrawCmd::PushClip { .. } | DrawCmd::PushOpacity(_) | DrawCmd::PushTransform(_)
        )
    }
    fn is_pop(&self) -> bool {
        matches!(
            self,
            DrawCmd::PopClip | DrawCmd::PopOpacity | DrawCmd::PopTransform
        )
    }

    /// Where this command may paint, in its own coordinates; `None` for
    /// one with no bound known here (a `Text` run) - or `Some(ZERO)` for a
    /// push / pop, which paints nothing itself. Generous: glyphs reach an
    /// em and a half above the baseline and half an em past either end.
    fn ink(&self) -> Option<Rect> {
        Some(match self {
            DrawCmd::FillRect { rect, .. }
            | DrawCmd::BackgroundRect { rect, .. }
            | DrawCmd::FillRoundRect { rect, .. }
            | DrawCmd::BackgroundRoundRect { rect, .. }
            | DrawCmd::Material { rect, .. }
            | DrawCmd::BackgroundMaterial { rect, .. }
            | DrawCmd::Gradient { rect, .. }
            | DrawCmd::BackgroundGradient { rect, .. } => *rect,
            DrawCmd::Border { outer, .. } => *outer,
            DrawCmd::BoxShadow {
                rect,
                offset,
                blur,
                spread,
                inset,
                ..
            }
            | DrawCmd::BackgroundShadow {
                rect,
                offset,
                blur,
                spread,
                inset,
                ..
            } => {
                if *inset {
                    *rect
                } else {
                    let reach = (blur + spread.max(0.0) + 1.0).max(0.0);
                    rect.translate(*offset).inflate(Edges::all(reach))
                }
            }
            DrawCmd::Text { .. } => return None,
            DrawCmd::Glyphs { origin, runs, .. } => {
                let (mut w, mut em) = (0.0f32, 0.0f32);
                for r in runs {
                    em = em.max(r.em);
                    w += r.glyphs.iter().map(|g| g.advance).sum::<f32>();
                }
                Rect::from_ltrb(
                    origin.x - em * 0.5,
                    origin.y - em * 1.5,
                    origin.x + w + em * 0.5,
                    origin.y + em * 0.6,
                )
            }
            DrawCmd::Image { dst, .. } | DrawCmd::BackgroundImage { dst, .. } => *dst,
            DrawCmd::FillPath { path, .. } => path.ink(None),
            DrawCmd::StrokePath { path, stroke, .. } => path.ink(Some(stroke)),
            DrawCmd::DecorationLine(l) => {
                let reach = l.thickness + l.wave_amplitude.unwrap_or(l.thickness * 2.0) + 1.0;
                Rect::from_ltrb(
                    l.p0.x.min(l.p1.x),
                    l.p0.y.min(l.p1.y),
                    l.p0.x.max(l.p1.x),
                    l.p0.y.max(l.p1.y),
                )
                .inflate(Edges::all(reach))
            }
            _ => Rect::ZERO,
        })
    }
}

/// How deep [`DisplayList::damage_from`] follows nested pushes - on the
/// stack, no allocation in a frame; a list nested deeper damages all.
const DAMAGE_DEPTH: usize = 32;

/// The indices of the `Push*` commands still open before `cmds[end]`,
/// outermost first, and how many; `None` deeper than [`DAMAGE_DEPTH`].
fn open_pushes(cmds: &[DrawCmd], end: usize) -> Option<([u32; DAMAGE_DEPTH], usize)> {
    let (mut open, mut n) = ([0u32; DAMAGE_DEPTH], 0);
    for (i, cmd) in cmds[..end].iter().enumerate() {
        if cmd.is_push() {
            *open.get_mut(n)? = i as u32;
            n += 1;
        } else if cmd.is_pop() {
            n = n.saturating_sub(1);
        }
    }
    Some((open, n))
}

/// The union of what `cmds[range]` paints, in the list's space: each
/// command's [`DrawCmd::ink`] through the transforms open around it,
/// cut by the clips. `None` if one has no bound.
fn ink_of(cmds: &[DrawCmd], range: std::ops::Range<usize>) -> Option<Rect> {
    if range.is_empty() {
        return Some(Rect::ZERO);
    }
    let mut m = Affine::IDENTITY;
    let mut clip: Option<Rect> = None;
    // what each open push replaced, on the stack (`DAMAGE_DEPTH`)
    let mut saved = [(Affine::IDENTITY, None::<Rect>); DAMAGE_DEPTH];
    let mut depth = 0;
    let mut ink = Rect::ZERO;
    for (i, cmd) in cmds[..range.end].iter().enumerate() {
        if cmd.is_push() {
            *saved.get_mut(depth)? = (m, clip);
            depth += 1;
        }
        match cmd {
            DrawCmd::PushTransform(t) => m = t.then(m),
            DrawCmd::PushClip { rect, .. } => {
                let r = m.transform_rect_bounds(*rect);
                clip = Some(match clip {
                    Some(c) => c.intersection(r).unwrap_or(Rect::ZERO),
                    None => r,
                });
            }
            DrawCmd::PushOpacity(_) => {}
            DrawCmd::PopClip | DrawCmd::PopOpacity | DrawCmd::PopTransform => {
                if depth > 0 {
                    depth -= 1;
                    (m, clip) = saved[depth];
                }
            }
            _ if i >= range.start => {
                let r = cmd.ink()?;
                if r.is_empty() {
                    continue;
                }
                let r = m.transform_rect_bounds(r);
                let r = match clip {
                    Some(c) => c.intersection(r).unwrap_or(Rect::ZERO),
                    None => r,
                };
                ink = ink.union(r);
            }
            _ => {}
        }
    }
    Some(ink)
}

// ---------------------------------------------------------------------------
// Recording backend
// ---------------------------------------------------------------------------

/// One recorded drawing operation.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawCmd {
    FillRect {
        rect: Rect,
        color: Color,
    },
    /// Authored CSS background counterpart of `FillRect` (ADR-0294).
    BackgroundRect {
        rect: Rect,
        color: Color,
    },
    FillRoundRect {
        rect: Rect,
        corners: Corners,
        color: Color,
    },
    /// Authored CSS background counterpart of `FillRoundRect` (ADR-0294).
    BackgroundRoundRect {
        rect: Rect,
        corners: Corners,
        color: Color,
    },
    Border {
        outer: Rect,
        corners: Corners,
        border: BorderSpec,
    },
    BoxShadow {
        rect: Rect,
        corners: Corners,
        color: Color,
        offset: Point,
        blur: f32,
        spread: f32,
        inset: bool,
    },
    /// Authored CSS background counterpart of `BoxShadow` (ADR-0294).
    BackgroundShadow {
        rect: Rect,
        corners: Corners,
        color: Color,
        offset: Point,
        blur: f32,
        spread: f32,
        inset: bool,
    },
    Text {
        origin: Point,
        run: TextRun,
    },
    Glyphs {
        /// baseline-left point
        origin: Point,
        runs: Vec<GlyphRun>,
        color: Color,
    },
    Image {
        dst: Rect,
        image: ImageHandle,
        opacity: f32,
        tile: bool,
    },
    /// Authored CSS background counterpart of `Image` (ADR-0294).
    BackgroundImage {
        dst: Rect,
        image: ImageHandle,
        opacity: f32,
        tile: bool,
    },
    Gradient {
        rect: Rect,
        corners: Corners,
        gradient: Gradient,
    },
    /// Authored CSS background counterpart of `Gradient` (ADR-0294).
    BackgroundGradient {
        rect: Rect,
        corners: Corners,
        gradient: Gradient,
    },
    DecorationLine(DecorationLine),
    FillPath {
        path: Path,
        rule: FillRule,
        color: Color,
    },
    StrokePath {
        path: Path,
        stroke: Stroke,
        color: Color,
    },
    /// [`Canvas::material`] (ADR-0271)
    Material {
        rect: Rect,
        corners: Corners,
        names: std::sync::Arc<str>,
    },
    /// Authored CSS background counterpart of `Material` (ADR-0294).
    BackgroundMaterial {
        rect: Rect,
        corners: Corners,
        names: std::sync::Arc<str>,
    },
    PushClip {
        rect: Rect,
        corners: Corners,
    },
    PopClip,
    PushOpacity(f32),
    PopOpacity,
    PushTransform(Affine),
    PopTransform,
}

/// Where a box showing a system material is ([`DisplayList::materials`],
/// ADR-0271).
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialRegion {
    /// the box, in the list's space (the bounds of its transformed rect)
    pub rect: Rect,
    /// its corners' radii, as painted
    pub corners: Corners,
    /// what the clips open around it leave, in the list's space; `None`
    /// unclipped
    pub clip: Option<Rect>,
    /// the page's names, space-separated (ADR-0270)
    pub names: std::sync::Arc<str>,
    /// under an `opacity` group: a backend that draws the group apart
    /// can't clear through it
    pub in_opacity: bool,
}

/// The command range one painted box (and its subtree) occupies in a
/// [`DisplayList`], recorded via [`RecordingCanvas::enter_node`] /
/// [`leave_node`](RecordingCanvas::leave_node).
///
/// **Why:** a paint-only change (`:hover`, class toggle, a focus ring - the
/// things that fire on every mouse-move over a list) currently makes the engine
/// walk the whole box tree and rebuild every `DrawCmd`. On a laptop that is
/// milliseconds of CPU and megabytes of allocation *per frame while the pointer
/// moves*. With per-node spans the engine can re-emit only the box that changed
/// and splice it back in - and hand the backend a damage rect so it can redraw
/// just that region. See
/// `docs/adrs/ADR-0028.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeSpan {
    /// opaque owner id (the engine passes a DOM node id as `u64`)
    pub owner: u64,
    /// `cmds[start..end]` - the box's own commands followed by its subtree's,
    /// balanced (every `Push*` in the range has its `Pop*`)
    pub start: u32,
    pub end: u32,
}

/// An ordered list of [`DrawCmd`]s - the engine's paint output, replayable by
/// any backend. Build one only through [`RecordingCanvas`]; consume it with
/// [`replay`](DisplayList::replay) or read it via [`cmds`](DisplayList::cmds).
///
/// `spans` (when the recorder was driven with `enter_node`/`leave_node`) lets a
/// caller find and replace one box's commands in place - see [`NodeSpan`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisplayList {
    cmds: Vec<DrawCmd>,
    spans: Vec<NodeSpan>,
}

// Reject only proven separation. Keep invalid geometry on the normal
// rendering path. Most lists have only the page translation.
fn touches_damage(m: Affine, r: Rect, damage: Rect) -> bool {
    let b = if m.a == 1. && m.d == 1. && m.b == 0. && m.c == 0. {
        r.translate(Point::new(m.tx, m.ty))
    } else {
        m.transform_rect_bounds(r)
    };
    !(b.right() < damage.x
        || b.x > damage.right()
        || b.bottom() < damage.y
        || b.y > damage.bottom())
}

impl DisplayList {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.cmds.len()
    }
    pub fn is_empty(&self) -> bool {
        self.cmds.is_empty()
    }
    /// The recorded commands, in paint order.
    pub fn cmds(&self) -> &[DrawCmd] {
        &self.cmds
    }
    /// Replace command `i` in place (same slot, so no span moves). `false` if
    /// `i` is out of range. For a value-only change - a transform's matrix -
    /// where re-recording the list would be wasted work.
    pub fn set_cmd(&mut self, i: usize, cmd: DrawCmd) -> bool {
        match self.cmds.get_mut(i) {
            Some(slot) => {
                *slot = cmd;
                true
            }
            None => false,
        }
    }
    pub fn iter(&self) -> std::slice::Iter<'_, DrawCmd> {
        self.cmds.iter()
    }
    /// Visit image command slots and their transformed, clipped ink bounds.
    /// `None` bounds conservatively require full damage if nesting exceeds
    /// the same stack limit used by [`Self::damage_from`]. No allocation.
    pub fn visit_images(&self, mut visit: impl FnMut(usize, &ImageHandle, Option<Rect>)) {
        let mut m = Affine::IDENTITY;
        let mut clip: Option<Rect> = None;
        let mut saved = [(Affine::IDENTITY, None::<Rect>); DAMAGE_DEPTH];
        let mut depth = 0;
        let mut known = true;
        for (i, cmd) in self.cmds.iter().enumerate() {
            if cmd.is_push() {
                if let Some(slot) = saved.get_mut(depth) {
                    *slot = (m, clip);
                } else {
                    known = false;
                }
                depth += 1;
            }
            match cmd {
                DrawCmd::PushTransform(t) => m = t.then(m),
                DrawCmd::PushClip { rect, .. } => {
                    let r = m.transform_rect_bounds(*rect);
                    clip = Some(clip.map_or(r, |c| c.intersection(r).unwrap_or(Rect::ZERO)));
                }
                DrawCmd::PopClip | DrawCmd::PopOpacity | DrawCmd::PopTransform => {
                    if depth > 0 {
                        depth -= 1;
                        if let Some(&(matrix, bounds)) = saved.get(depth) {
                            (m, clip) = (matrix, bounds);
                            known = true;
                        }
                    }
                }
                DrawCmd::Image { dst, image, .. } | DrawCmd::BackgroundImage { dst, image, .. } => {
                    let bounds = known.then(|| {
                        let r = m.transform_rect_bounds(*dst);
                        clip.map_or(r, |c| c.intersection(r).unwrap_or(Rect::ZERO))
                    });
                    visit(i, image, bounds);
                }
                _ => {}
            }
        }
    }
    /// Per-box command ranges, in the order boxes *finished* painting
    /// (post-order: a parent's span closes after all its children's). Empty
    /// unless the recorder was driven with `enter_node`/`leave_node`.
    pub fn spans(&self) -> &[NodeSpan] {
        &self.spans
    }
    /// Replace `cmds[range]` with `new` and shift every affected span, keeping
    /// `spans` consistent. `range` must equal some span's `start..end` (a box
    /// subtree). Spans strictly inside `range` are dropped and replaced by
    /// `new_spans` (their indices are relative to `new`, rebased to `range.start`).
    /// `new` is borrowed and cloned into place so the caller can splice straight
    /// from a pooled scratch [`RecordingCanvas`].
    pub fn splice_subtree(
        &mut self,
        range: std::ops::Range<usize>,
        new: &[DrawCmd],
        new_spans: &[NodeSpan],
    ) {
        let (start, end) = (range.start, range.end);
        let delta = new.len() as i64 - range.len() as i64;
        self.cmds.splice(range, new.iter().cloned());
        let old = self
            .subtree_spans(start, end, new_spans)
            .unwrap_or_else(|| {
                let at = self.remove_ambiguous_spans(start, end, new_spans);
                at..at
            });
        if delta != 0 {
            let shift = |v: u32| (v as i64 + delta) as u32;
            // A preceding sibling can end at the insertion point of an
            // empty box. Shifting that sibling would break post-order.
            for s in &mut self.spans[old.end..] {
                if s.start as usize >= end {
                    s.start = shift(s.start);
                }
                // Ancestors keep their start but grow or shrink with the subtree.
                if s.end as usize >= end {
                    s.end = shift(s.end);
                }
            }
        }
        let base = start as u32;
        self.spans.splice(
            old,
            new_spans.iter().map(|ns| NodeSpan {
                owner: ns.owner,
                start: ns.start + base,
                end: ns.end + base,
            }),
        );
    }

    // Recording closes boxes in post-order, so ends are nondecreasing. Skip
    // the prefix, then stop at the owner (a parent may cover the same range).
    // Empty boxes on either boundary need the owner checks below (ADR-0065).
    fn subtree_spans(
        &self,
        start: usize,
        end: usize,
        new_spans: &[NodeSpan],
    ) -> Option<std::ops::Range<usize>> {
        let root = new_spans.last()?.owner;
        let first = self.spans.partition_point(|s| s.end as usize <= start);
        if start == end || (first > 0 && self.spans[first - 1].start as usize == start) {
            return None;
        }
        for (i, s) in self.spans.iter().enumerate().skip(first) {
            if (s.start as usize) < start || s.end as usize > end || s.start as usize == end {
                break;
            }
            if s.owner == root {
                return (s.start as usize == start && s.end as usize == end)
                    .then_some(first..i + 1);
            }
        }
        None
    }

    fn remove_ambiguous_spans(
        &mut self,
        start: usize,
        end: usize,
        new_spans: &[NodeSpan],
    ) -> usize {
        // In post-order a subtree's spans are one contiguous run: remember
        // where it was, so the re-emitted spans (post-order too) go back in
        // the same place and the list stays in post-order without a sort.
        let mut first_removed: Option<usize> = None;
        // The run ends with the replaced root's own span (the last of the
        // re-emitted ones). An ancestor that drew nothing of its own around
        // it covers the same range, and comes after it: it stays.
        let root = new_spans.last().map(|s| s.owner);
        let mut past_root = false;
        let mut i = 0usize;
        self.spans.retain(|s| {
            let s = *s;
            let idx = i;
            i += 1;
            let inside = s.start as usize >= start && s.end as usize <= end;
            if !inside || past_root {
                return true;
            }
            // A zero-length span (a box that emitted nothing) sitting exactly
            // on the range's start or end is ambiguous: it may be inside the
            // replaced subtree, or the neighbouring sibling before / after
            // it. Only the re-emitted spans know - drop it only if its owner
            // is among them (it gets re-added below).
            let on_boundary =
                s.start == s.end && (s.start as usize == start || s.start as usize == end);
            let keep = on_boundary && !new_spans.iter().any(|n| n.owner == s.owner);
            if !keep {
                // the first removed one: nothing before it was dropped, so its
                // original index is also where the run goes back
                first_removed.get_or_insert(idx);
                past_root = Some(s.owner) == root;
            }
            keep
        });
        first_removed.unwrap_or(self.spans.len())
    }
    /// Take ownership of the command vec (e.g. for tests / transforms).
    pub fn into_cmds(self) -> Vec<DrawCmd> {
        self.cmds
    }
    /// Take ownership of both the commands and the per-node spans.
    pub fn into_parts(self) -> (Vec<DrawCmd>, Vec<NodeSpan>) {
        (self.cmds, self.spans)
    }
    /// Replay into another canvas (e.g. a real backend). Commands are borrowed -
    /// nothing is cloned, so this is cheap to run every frame.
    pub fn replay(&self, c: &mut dyn Canvas) {
        for cmd in &self.cmds {
            Self::replay_one(cmd, c);
        }
    }

    /// Replay into an already clipped canvas. `damage` is an outer bound
    /// in display-list coordinates, including the backend's antialias fringe.
    /// This skips work outside that bound without installing a clip itself.
    pub fn replay_clipped(&self, c: &mut dyn Canvas, damage: Rect) {
        let mut matrix = Affine::IDENTITY;
        let mut visible = true;
        let mut stack = [(matrix, visible); DAMAGE_DEPTH];
        let mut depth = 0;
        for (i, cmd) in self.cmds.iter().enumerate() {
            if cmd.is_push() {
                let Some(slot) = stack.get_mut(depth) else {
                    // The backend already holds the open scopes. Finish in
                    // order, including their pops, without further culling.
                    for rest in &self.cmds[i..] {
                        Self::replay_one(rest, c);
                    }
                    return;
                };
                *slot = (matrix, visible);
                depth += 1;
            }
            match cmd {
                DrawCmd::PushTransform(t) => matrix = t.then(matrix),
                DrawCmd::PushClip { rect, .. } => {
                    visible &= touches_damage(matrix, *rect, damage);
                }
                DrawCmd::PushOpacity(_) => {}
                DrawCmd::PopTransform | DrawCmd::PopClip | DrawCmd::PopOpacity => {
                    depth = depth.saturating_sub(1);
                    (matrix, visible) = stack[depth];
                }
                _ if !visible => continue,
                _ => {
                    // Damage estimates for glyphs and shadows can be too
                    // small for font overhangs or backend blur kernels.
                    let bounds = match cmd {
                        DrawCmd::Glyphs { origin, runs, .. } => c.glyph_bounds(*origin, runs),
                        DrawCmd::BoxShadow { .. } | DrawCmd::BackgroundShadow { .. } => None,
                        _ => cmd.ink(),
                    };
                    if let Some(rect) = bounds
                        && !touches_damage(matrix, rect, damage)
                    {
                        continue;
                    }
                }
            }
            Self::replay_one(cmd, c);
        }
    }

    /// Replay one subtree's content, omitting explicitly authored CSS backgrounds.
    /// Control fills, glyphs, paths and all balanced state frames survive.
    pub fn replay_range_foreground(&self, c: &mut dyn Canvas, range: std::ops::Range<usize>) {
        for cmd in &self.cmds[range] {
            if !cmd.is_background() {
                Self::replay_one(cmd, c);
            }
        }
    }

    /// Compatibility name for [`Self::replay_range_foreground`]. A fill's role,
    /// not its geometry, determines whether it is omitted (ADR-0294).
    pub fn replay_range_no_fill(&self, c: &mut dyn Canvas, range: std::ops::Range<usize>) {
        self.replay_range_foreground(c, range);
    }

    /// Where this list paints differently from `old`, in the lists' own
    /// (viewport) space - the damage of a frame that re-recorded the whole
    /// list (a relayout, ADR-0259). `Some(Rect::ZERO)`: they paint the same.
    /// `None`: no bound short of everything (a [`DrawCmd::Text`], whose
    /// extent only the backend knows).
    ///
    /// The commands both lists share at the start and at the end paint the
    /// same, if those at the end are under the same open `Push*`es in both;
    /// the damage is the ink of what lies between, in either list, through
    /// its transforms and clips. A box that changed size thus damages its
    /// own ink and that of whatever moved with it, not the window.
    pub fn damage_from(&self, old: &DisplayList) -> Option<Rect> {
        let (a, b) = (&old.cmds[..], &self.cmds[..]);
        let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let most = a.len().min(b.len()) - prefix;
        let mut suffix = a
            .iter()
            .rev()
            .zip(b.iter().rev())
            .take(most)
            .take_while(|(x, y)| x == y)
            .count();
        // The shared tail paints the same only under the same open pushes:
        // where they differ (a changed opacity or transform whose content
        // didn't change), the tail starts after the differing push's pop.
        let (sa, na) = open_pushes(a, a.len() - suffix)?;
        let (sb, nb) = open_pushes(b, b.len() - suffix)?;
        let differ = |(x, y): (&u32, &u32)| a[*x as usize] != b[*y as usize];
        if na != nb {
            suffix = 0; // unbalanced: no shared context to trust
        } else if let Some(level) = sa[..na].iter().zip(&sb[..nb]).position(differ) {
            let start = b.len() - suffix;
            let mut depth = nb;
            let mut cut = 0;
            for (i, cmd) in b[start..].iter().enumerate() {
                if cmd.is_push() {
                    depth += 1;
                } else if cmd.is_pop() {
                    depth -= 1;
                    if depth == level {
                        cut = suffix - (i + 1);
                        break;
                    }
                }
            }
            suffix = cut;
        }
        let mut damage = Rect::ZERO;
        for (list, end) in [(a, a.len() - suffix), (b, b.len() - suffix)] {
            damage = damage.union(ink_of(list, prefix..end)?);
        }
        Some(damage)
    }

    /// The boxes that show a system material ([`DrawCmd::Material`],
    /// ADR-0271), in paint order, where they are in the list's (viewport)
    /// space: through the transforms open around each (its bounds), cut by
    /// the clips. What a host shapes its material views to. Empty, without
    /// allocating, for a list with none.
    pub fn materials(&self) -> Vec<MaterialRegion> {
        let mut out = Vec::new();
        if !self.cmds.iter().any(|c| {
            matches!(
                c,
                DrawCmd::Material { .. } | DrawCmd::BackgroundMaterial { .. }
            )
        }) {
            return out;
        }
        let mut m = Affine::IDENTITY;
        let mut clip: Option<Rect> = None;
        let mut opacity = 0u32;
        let mut saved: Vec<(Affine, Option<Rect>, u32)> = Vec::new();
        for cmd in &self.cmds {
            if cmd.is_push() {
                saved.push((m, clip, opacity));
            }
            match cmd {
                DrawCmd::PushTransform(t) => m = t.then(m),
                DrawCmd::PushClip { rect, .. } => {
                    let r = m.transform_rect_bounds(*rect);
                    clip = Some(match clip {
                        Some(c) => c.intersection(r).unwrap_or(Rect::ZERO),
                        None => r,
                    });
                }
                DrawCmd::PushOpacity(_) => opacity += 1,
                DrawCmd::PopClip | DrawCmd::PopOpacity | DrawCmd::PopTransform => {
                    if let Some(s) = saved.pop() {
                        (m, clip, opacity) = s;
                    }
                }
                DrawCmd::Material {
                    rect,
                    corners,
                    names,
                    ..
                }
                | DrawCmd::BackgroundMaterial {
                    rect,
                    corners,
                    names,
                    ..
                } => out.push(MaterialRegion {
                    rect: m.transform_rect_bounds(*rect),
                    corners: *corners,
                    clip,
                    names: names.clone(),
                    in_opacity: opacity > 0,
                }),
                _ => {}
            }
        }
        out
    }

    fn replay_one(cmd: &DrawCmd, c: &mut dyn Canvas) {
        let background = cmd.is_background();
        if background {
            c.begin_background();
        }
        match cmd {
            &DrawCmd::FillRect { rect, color, .. }
            | &DrawCmd::BackgroundRect { rect, color, .. } => c.fill_rect(rect, color),
            &DrawCmd::FillRoundRect {
                rect,
                corners,
                color,
                ..
            }
            | &DrawCmd::BackgroundRoundRect {
                rect,
                corners,
                color,
                ..
            } => c.fill_round_rect(rect, corners, color),
            DrawCmd::Border {
                outer,
                corners,
                border,
            } => c.stroke_border(*outer, *corners, border),
            &DrawCmd::BoxShadow {
                rect,
                corners,
                color,
                offset,
                blur,
                spread,
                inset,
                ..
            }
            | &DrawCmd::BackgroundShadow {
                rect,
                corners,
                color,
                offset,
                blur,
                spread,
                inset,
                ..
            } => c.box_shadow(rect, corners, color, offset, blur, spread, inset),
            DrawCmd::Text { origin, run } => c.draw_text(*origin, run),
            DrawCmd::Glyphs {
                origin,
                runs,
                color,
            } => c.draw_glyphs(*origin, runs, *color),
            DrawCmd::Image {
                dst,
                image,
                opacity,
                tile,
                ..
            }
            | DrawCmd::BackgroundImage {
                dst,
                image,
                opacity,
                tile,
                ..
            } => c.draw_image(*dst, image.clone(), *opacity, *tile),
            DrawCmd::Gradient {
                rect,
                corners,
                gradient,
                ..
            }
            | DrawCmd::BackgroundGradient {
                rect,
                corners,
                gradient,
                ..
            } => c.fill_gradient(*rect, *corners, gradient),
            &DrawCmd::DecorationLine(line) => c.draw_decoration_line(line),
            DrawCmd::FillPath { path, rule, color } => c.fill_path(path, *rule, *color),
            DrawCmd::StrokePath {
                path,
                stroke,
                color,
            } => c.stroke_path(path, stroke, *color),
            DrawCmd::Material {
                rect,
                corners,
                names,
                ..
            }
            | DrawCmd::BackgroundMaterial {
                rect,
                corners,
                names,
                ..
            } => c.material(*rect, *corners, names),
            &DrawCmd::PushClip { rect, corners } => c.push_clip_rect(rect, corners),
            DrawCmd::PopClip => c.pop_clip(),
            &DrawCmd::PushOpacity(o) => c.push_opacity(o),
            DrawCmd::PopOpacity => c.pop_opacity(),
            &DrawCmd::PushTransform(m) => c.push_transform(m),
            DrawCmd::PopTransform => c.pop_transform(),
        }
        if background {
            c.end_background();
        }
    }
}

impl<'a> IntoIterator for &'a DisplayList {
    type Item = &'a DrawCmd;
    type IntoIter = std::slice::Iter<'a, DrawCmd>;
    fn into_iter(self) -> Self::IntoIter {
        self.cmds.iter()
    }
}

/// The kind of a `push_*` frame, so `pop_*` can be checked against it in debug.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Frame {
    Clip,
    Opacity,
    Transform,
}

/// A [`Canvas`] that records into a [`DisplayList`].
pub struct RecordingCanvas {
    size: rwg_geom::Size,
    list: DisplayList,
    /// open `push_*` frames; must be empty at [`finish`](Self::finish).
    stack: Vec<Frame>,
    /// open `enter_node` scopes: `(owner, start index)`
    open_nodes: Vec<(u64, u32)>,
    background_depth: u32,
}

impl RecordingCanvas {
    pub fn new(size: rwg_geom::Size) -> Self {
        RecordingCanvas {
            size,
            list: DisplayList::new(),
            stack: Vec::new(),
            open_nodes: Vec::new(),
            background_depth: 0,
        }
    }
    /// The list recorded so far (finished lists are usually taken by [`Self::finish`]).
    pub fn list(&self) -> &DisplayList {
        &self.list
    }
    /// Reuse this recorder for another pass: clears the list and the open
    /// frame / node stacks but keeps their allocated capacity, so a pooled
    /// recorder (incremental repaint) does no per-frame allocation.
    pub fn reset(&mut self, size: rwg_geom::Size) {
        self.size = size;
        self.list.cmds.clear();
        self.list.spans.clear();
        self.stack.clear();
        self.open_nodes.clear();
        self.background_depth = 0;
    }
    /// Begin the command span for one box (see [`NodeSpan`] - this is what makes
    /// incremental repaint possible). Pair with [`leave_node`](Self::leave_node);
    /// nesting mirrors the box tree. Optional: a recorder never told about nodes
    /// just produces an empty `spans`.
    pub fn enter_node(&mut self, owner: u64) {
        self.open_nodes.push((owner, self.list.cmds.len() as u32));
    }
    /// Close the innermost [`enter_node`](Self::enter_node) scope.
    pub fn leave_node(&mut self) {
        match self.open_nodes.pop() {
            Some((owner, start)) => self.list.spans.push(NodeSpan {
                owner,
                start,
                end: self.list.cmds.len() as u32,
            }),
            None => debug_assert!(false, "leave_node with no open enter_node"),
        }
    }
    pub fn finish(self) -> DisplayList {
        debug_assert_eq!(self.background_depth, 0, "unbalanced background scope");
        debug_assert!(
            self.stack.is_empty(),
            "unbalanced push/pop in recording: {} frame(s) still open: {:?}",
            self.stack.len(),
            self.stack
        );
        debug_assert!(
            self.open_nodes.is_empty(),
            "unbalanced enter_node/leave_node: {} still open",
            self.open_nodes.len()
        );
        self.list
    }
    fn push(&mut self, cmd: DrawCmd) {
        let cmd = if self.background_depth > 0 {
            match cmd {
                DrawCmd::FillRect { rect, color } => DrawCmd::BackgroundRect { rect, color },
                DrawCmd::FillRoundRect {
                    rect,
                    corners,
                    color,
                } => DrawCmd::BackgroundRoundRect {
                    rect,
                    corners,
                    color,
                },
                DrawCmd::Gradient {
                    rect,
                    corners,
                    gradient,
                } => DrawCmd::BackgroundGradient {
                    rect,
                    corners,
                    gradient,
                },
                DrawCmd::Image {
                    dst,
                    image,
                    opacity,
                    tile,
                } => DrawCmd::BackgroundImage {
                    dst,
                    image,
                    opacity,
                    tile,
                },
                DrawCmd::BoxShadow {
                    rect,
                    corners,
                    color,
                    offset,
                    blur,
                    spread,
                    inset,
                } => DrawCmd::BackgroundShadow {
                    rect,
                    corners,
                    color,
                    offset,
                    blur,
                    spread,
                    inset,
                },
                DrawCmd::Material {
                    rect,
                    corners,
                    names,
                } => DrawCmd::BackgroundMaterial {
                    rect,
                    corners,
                    names,
                },
                other => other,
            }
        } else {
            cmd
        };
        self.list.cmds.push(cmd);
    }
    fn pop_frame(&mut self, want: Frame) {
        match self.stack.pop() {
            Some(got) => debug_assert_eq!(got, want, "pop_{want:?} without a matching push"),
            None => debug_assert!(false, "pop_{want:?} with no open frame"),
        }
    }
}

impl Canvas for RecordingCanvas {
    fn begin_background(&mut self) {
        self.background_depth += 1;
    }
    fn end_background(&mut self) {
        debug_assert!(self.background_depth > 0, "background end without begin");
        self.background_depth = self.background_depth.saturating_sub(1);
    }

    fn size(&self) -> rwg_geom::Size {
        self.size
    }
    fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.push(DrawCmd::FillRect { rect, color });
    }
    fn fill_round_rect(&mut self, rect: Rect, corners: Corners, color: Color) {
        self.push(DrawCmd::FillRoundRect {
            rect,
            corners,
            color,
        });
    }
    fn stroke_border(&mut self, outer: Rect, corners: Corners, border: &BorderSpec) {
        self.push(DrawCmd::Border {
            outer,
            corners,
            border: *border,
        });
    }
    fn fill_path(&mut self, path: &Path, rule: FillRule, color: Color) {
        self.push(DrawCmd::FillPath {
            path: path.clone(),
            rule,
            color,
        });
    }
    fn stroke_path(&mut self, path: &Path, stroke: &Stroke, color: Color) {
        self.push(DrawCmd::StrokePath {
            path: path.clone(),
            stroke: *stroke,
            color,
        });
    }
    fn box_shadow(
        &mut self,
        rect: Rect,
        corners: Corners,
        color: Color,
        offset: Point,
        blur: f32,
        spread: f32,
        inset: bool,
    ) {
        self.push(DrawCmd::BoxShadow {
            rect,
            corners,
            color,
            offset,
            blur,
            spread,
            inset,
        });
    }
    fn draw_text(&mut self, origin: Point, run: &TextRun) {
        self.push(DrawCmd::Text {
            origin,
            run: run.clone(),
        });
    }
    fn draw_glyphs(&mut self, origin: Point, runs: &[GlyphRun], color: Color) {
        self.push(DrawCmd::Glyphs {
            origin,
            runs: runs.to_vec(),
            color,
        });
    }
    fn draw_image(&mut self, dst: Rect, image: ImageHandle, opacity: f32, tile: bool) {
        self.push(DrawCmd::Image {
            dst,
            image,
            opacity,
            tile,
        });
    }
    fn fill_gradient(&mut self, rect: Rect, corners: Corners, gradient: &Gradient) {
        self.push(DrawCmd::Gradient {
            rect,
            corners,
            gradient: gradient.clone(),
        });
    }
    fn draw_decoration_line(&mut self, line: DecorationLine) {
        self.push(DrawCmd::DecorationLine(line));
    }
    fn material(&mut self, rect: Rect, corners: Corners, names: &str) {
        self.push(DrawCmd::Material {
            rect,
            corners,
            names: names.into(),
        });
    }
    fn push_clip_rect(&mut self, rect: Rect, corners: Corners) {
        self.stack.push(Frame::Clip);
        self.push(DrawCmd::PushClip { rect, corners });
    }
    fn pop_clip(&mut self) {
        self.pop_frame(Frame::Clip);
        self.push(DrawCmd::PopClip);
    }
    fn push_opacity(&mut self, opacity: f32) {
        self.stack.push(Frame::Opacity);
        self.push(DrawCmd::PushOpacity(opacity));
    }
    fn pop_opacity(&mut self) {
        self.pop_frame(Frame::Opacity);
        self.push(DrawCmd::PopOpacity);
    }
    fn push_transform(&mut self, m: Affine) {
        self.stack.push(Frame::Transform);
        self.push(DrawCmd::PushTransform(m));
    }
    fn pop_transform(&mut self) {
        self.pop_frame(Frame::Transform);
        self.push(DrawCmd::PopTransform);
    }
    fn enter_node(&mut self, owner: u64) {
        RecordingCanvas::enter_node(self, owner)
    }
    fn leave_node(&mut self) {
        RecordingCanvas::leave_node(self)
    }
}

#[cfg(test)]
mod tests {
    fn list(f: impl FnOnce(&mut RecordingCanvas)) -> DisplayList {
        let mut c = RecordingCanvas::new(rwg_geom::Size::new(400.0, 300.0));
        f(&mut c);
        c.finish()
    }

    fn fill(c: &mut RecordingCanvas, x: f32, w: f32) {
        c.fill_rect(Rect::new(x, 10.0, w, 20.0), Color::rgb(255, 0, 0));
    }

    #[test]
    fn clipped_replay_preserves_scopes_and_unbounded_draws() {
        let scene = |c: &mut RecordingCanvas, all: bool| {
            if all {
                fill(c, 200., 5.);
            }
            c.push_transform(Affine::translate(50., 0.));
            c.push_opacity(0.5);
            c.push_transform(Affine::scale(2., 1.));
            fill(c, 5., 6.); // 60..72
            c.push_clip_rect(Rect::new(100., 0., 10., 50.), Corners::ZERO);
            if all {
                fill(c, 5., 6.); // inside damage, outside this clip
            }
            c.pop_clip();
            c.pop_transform();
            fill(c, 12., 3.);
            c.pop_opacity();
            c.pop_transform();
            c.begin_background();
            fill(c, 60., 10.);
            c.end_background();
            c.draw_glyphs(Point::new(300., 200.), &[], Color::BLACK);
        };
        let original = list(|c| scene(c, true));
        let clipped = list(|c| original.replay_clipped(c, Rect::new(63., 12., 1., 1.)));
        assert_eq!(clipped, list(|c| scene(c, false)));
    }

    #[test]
    fn clipped_replay_finishes_deep_lists_without_losing_pops() {
        let original = list(|c| {
            for _ in 0..=DAMAGE_DEPTH {
                c.push_transform(Affine::translate(1., 0.));
            }
            fill(c, 100., 5.);
            for _ in 0..=DAMAGE_DEPTH {
                c.pop_transform();
            }
            fill(c, 0., 5.);
        });
        let replayed = list(|c| original.replay_clipped(c, Rect::new(1., 12., 1., 1.)));
        assert_eq!(replayed, original);
    }

    /// ADR-0259: a box that grew damages its old and new extent; what
    /// before and after it didn't change isn't damaged.
    #[test]
    fn damage_is_what_changed_between_two_lists() {
        let old = list(|c| {
            fill(c, 0.0, 10.0);
            fill(c, 100.0, 20.0);
            fill(c, 300.0, 10.0);
        });
        let new = list(|c| {
            fill(c, 0.0, 10.0);
            fill(c, 100.0, 40.0);
            fill(c, 300.0, 10.0);
        });
        assert_eq!(
            new.damage_from(&old),
            Some(Rect::new(100.0, 10.0, 40.0, 20.0))
        );
        assert_eq!(new.damage_from(&new.clone()), Some(Rect::ZERO));
        // a box added, and the list from nothing
        let more = list(|c| {
            fill(c, 0.0, 10.0);
            fill(c, 100.0, 20.0);
            fill(c, 200.0, 5.0);
            fill(c, 300.0, 10.0);
        });
        assert_eq!(
            more.damage_from(&old),
            Some(Rect::new(200.0, 10.0, 5.0, 20.0))
        );
        assert_eq!(
            old.damage_from(&DisplayList::new()),
            Some(Rect::new(0.0, 10.0, 310.0, 20.0))
        );
    }

    /// A path is recorded, replayed as it was, and damages its ink when it
    /// changes: the stroke's reach around both the old and the new line
    /// (ADR-0273).
    #[test]
    fn a_changed_path_damages_its_ink() {
        let stroke = Stroke::new(2.0).join(LineJoin::Round);
        let line = |y: f32| Path::polyline(&[Point::new(10.0, y), Point::new(50.0, y)]);
        let old = list(|c| {
            fill(c, 0.0, 5.0);
            c.stroke_path(&line(20.0), &stroke, Color::BLACK);
        });
        let new = list(|c| {
            fill(c, 0.0, 5.0);
            c.stroke_path(&line(30.0), &stroke, Color::BLACK);
        });
        assert_eq!(
            new.damage_from(&old),
            Some(Rect::from_ltrb(8.0, 18.0, 52.0, 32.0))
        );
        assert_eq!(new.damage_from(&new.clone()), Some(Rect::ZERO));

        let mut again = RecordingCanvas::new(rwg_geom::Size::new(100.0, 100.0));
        new.replay(&mut again);
        assert_eq!(again.finish().cmds(), new.cmds());
        let filled = list(|c| c.fill_path(&line(20.0), FillRule::EvenOdd, Color::BLACK));
        assert!(matches!(
            filled.cmds(),
            [DrawCmd::FillPath {
                rule: FillRule::EvenOdd,
                ..
            }]
        ));
    }

    /// The same content under a changed transform or opacity is damaged
    /// where it paints, through the transform and the clip around it.
    #[test]
    fn damage_follows_the_pushes_around_unchanged_content() {
        let moved = |dx: f32, alpha: f32| {
            list(|c| {
                fill(c, 0.0, 10.0);
                c.push_clip_rect(Rect::new(0.0, 0.0, 150.0, 300.0), Corners::default());
                c.push_opacity(alpha);
                c.push_transform(Affine::translate(dx, 0.0));
                fill(c, 100.0, 20.0);
                c.pop_transform();
                c.pop_opacity();
                c.pop_clip();
                fill(c, 300.0, 10.0);
            })
        };
        let old = moved(0.0, 1.0);
        // moved right by 10: 100..120 and 110..130 (the clip cuts at 150)
        assert_eq!(
            moved(10.0, 1.0).damage_from(&old),
            Some(Rect::new(100.0, 10.0, 30.0, 20.0))
        );
        // moved past the clip: only the visible part
        assert_eq!(
            moved(40.0, 1.0).damage_from(&old),
            Some(Rect::new(100.0, 10.0, 50.0, 20.0))
        );
        // faded: the same box, its pixels change
        assert_eq!(
            moved(0.0, 0.5).damage_from(&old),
            Some(Rect::new(100.0, 10.0, 20.0, 20.0))
        );
    }

    /// A text run's extent is the backend's: no bound.
    #[test]
    fn a_changed_text_run_damages_everything() {
        let run = |t: &str| TextRun {
            text: t.into(),
            font_family: "x".into(),
            font_size: 12.0,
            font_weight: 400,
            italic: false,
            color: Color::rgb(0, 0, 0),
            letter_spacing: 0.0,
            wrap_width: None,
            align: 0,
            line_height: 14.0,
            underline: false,
            line_through: false,
        };
        let old = list(|c| c.draw_text(Point::ZERO, &run("a")));
        let new = list(|c| c.draw_text(Point::ZERO, &run("b")));
        assert_eq!(new.damage_from(&old), None);
    }

    /// ADR-0236: toward a corner of a 200 x 100 box, the gradient line is at
    /// right angles to the other diagonal; a given angle stays.
    #[test]
    fn linear_angle_to_a_corner_follows_the_boxs_shape() {
        let rect = Rect::new(0.0, 0.0, 200.0, 100.0);
        let to = |right: bool, bottom: bool| {
            let a = Gradient::linear_angle(0.0, Some(ToCorner { right, bottom }), rect);
            (a * 100.0).round() / 100.0
        };
        // atan(100 / 200) = 26.57 degrees from "to top"
        assert_eq!(to(true, false), 26.57);
        assert_eq!(to(true, true), 153.43);
        assert_eq!(to(false, true), 206.57);
        assert_eq!(to(false, false), 333.43);
        let square = Rect::new(0.0, 0.0, 50.0, 50.0);
        let a = Gradient::linear_angle(
            0.0,
            Some(ToCorner {
                right: true,
                bottom: true,
            }),
            square,
        );
        assert!((a - 135.0).abs() < 1e-4);
        assert_eq!(Gradient::linear_angle(30.0, None, rect), 30.0);
    }

    /// ADR-0234: each size against a 200 x 100 box, centred and off-centre.
    #[test]
    fn radial_geometry_follows_css_images() {
        let rect = Rect::new(10.0, 20.0, 200.0, 100.0);
        let g = |circle: bool, size: RadialSize, at: (f32, f32)| {
            let r = Radial {
                circle,
                size,
                center: (BoxLength::Px(at.0), BoxLength::Px(at.1)),
                stops: Vec::new(),
            };
            let (c, rx, ry) = r.geometry(rect);
            (
                (c.x - rect.x, c.y - rect.y),
                (rx * 100.0).round() / 100.0,
                (ry * 100.0).round() / 100.0,
            )
        };
        let mid = (100.0, 50.0);
        // the default: an ellipse to the farthest corner, the farthest
        // side's 2:1 ratio, through (100, 50): sqrt(2) times the sides
        assert_eq!(
            Radial::new(Vec::new()).geometry(rect),
            (
                Point::new(110.0, 70.0),
                100.0 * 2f32.sqrt(),
                50.0 * 2f32.sqrt()
            )
        );
        assert_eq!(g(false, RadialSize::ClosestSide, mid), (mid, 100.0, 50.0));
        assert_eq!(g(true, RadialSize::ClosestSide, mid), (mid, 50.0, 50.0));
        assert_eq!(g(true, RadialSize::FarthestSide, mid), (mid, 100.0, 100.0));
        assert_eq!(
            g(true, RadialSize::FarthestCorner, mid),
            (mid, 111.8, 111.8)
        );
        // off-centre: at (20, 30) the closest corner is (0, 0), the
        // farthest (200, 100)
        assert_eq!(g(true, RadialSize::ClosestCorner, (20.0, 30.0)).1, 36.06);
        assert_eq!(g(true, RadialSize::FarthestCorner, (20.0, 30.0)).1, 193.13);
        assert_eq!(g(false, RadialSize::ClosestSide, (20.0, 30.0)).1, 20.0);
        assert_eq!(g(false, RadialSize::ClosestSide, (20.0, 30.0)).2, 30.0);
        // explicit sizes; a fraction of the box's width / height
        assert_eq!(g(true, RadialSize::Radius(15.0), mid), (mid, 15.0, 15.0));
        let r = Radial {
            circle: false,
            size: RadialSize::Radii(BoxLength::Fraction(0.25), BoxLength::Px(10.0)),
            center: (BoxLength::Fraction(0.0), BoxLength::Fraction(1.0)),
            stops: Vec::new(),
        };
        assert_eq!(r.geometry(rect), (Point::new(10.0, 120.0), 50.0, 10.0));
    }

    #[test]
    fn repeated_splices_match_fresh_recordings() {
        fn record(whole: bool, at: usize, widths: &[usize], empty_edges: bool) -> DisplayList {
            let mut c = RecordingCanvas::new(size(100., 100.));
            let fill =
                |c: &mut RecordingCanvas| c.fill_rect(Rect::new(0., 0., 1., 1.), Color::WHITE);
            if whole {
                c.enter_node(1);
            }
            for i in 0..5 {
                if i == at {
                    if whole {
                        c.enter_node(2); // same range as the target
                    }
                    c.enter_node(3);
                    for (j, &width) in widths.iter().enumerate() {
                        c.enter_node(10 + j as u64);
                        for _ in 0..width {
                            fill(&mut c);
                        }
                        c.leave_node();
                    }
                    c.leave_node();
                    if whole {
                        c.leave_node();
                    }
                } else if whole {
                    c.enter_node(20 + i as u64);
                    if !empty_edges || i.abs_diff(at) != 1 {
                        fill(&mut c);
                    }
                    c.leave_node();
                }
            }
            if whole {
                c.leave_node();
            }
            c.finish()
        }

        for at in [0, 2, 4] {
            for empty_edges in [false, true] {
                let mut list = record(true, at, &[1, 2], empty_edges);
                // Redistribute the same commands, change span count, grow and
                // shrink. Empty edge children share offsets with neighbours.
                for widths in [
                    &[2, 1][..],
                    &[3],
                    &[1, 2, 1],
                    &[1],
                    &[1, 0, 2],
                    &[0, 1, 2],
                    &[1, 2, 0],
                    &[1, 1, 1],
                ] {
                    let root = list.spans().iter().find(|s| s.owner == 3).unwrap();
                    let range = root.start as usize..root.end as usize;
                    let sub = record(false, at, widths, empty_edges);
                    list.splice_subtree(range, sub.cmds(), sub.spans());
                    assert_eq!(list, record(true, at, widths, empty_edges));
                }
            }
        }
    }

    #[test]
    fn growing_an_empty_span_keeps_the_prefix_in_post_order() {
        let record = |populated: bool, whole: bool| {
            let mut c = RecordingCanvas::new(size(10., 10.));
            let r = Rect::new(0., 0., 1., 1.);
            if whole {
                c.enter_node(1);
                c.fill_rect(r, Color::WHITE);
                c.leave_node();
            }
            c.enter_node(2);
            if populated {
                c.enter_node(3);
                c.fill_rect(r, Color::BLACK);
                c.leave_node();
                c.fill_rect(r, Color::WHITE);
            }
            c.leave_node();
            c.finish()
        };
        let mut list = record(false, true);
        let sub = record(true, false);
        list.splice_subtree(1..1, sub.cmds(), sub.spans());
        assert_eq!(list, record(true, true));
    }

    #[test]
    fn splice_keeps_empty_neighbour_spans_on_the_range_boundary() {
        // [0] fill (A), [1..3) B's two fills, then C - an empty box at 3.
        let mut c = RecordingCanvas::new(rwg_geom::Size::new(10.0, 10.0));
        let r = Rect::new(0.0, 0.0, 1.0, 1.0);
        c.enter_node(1);
        c.fill_rect(r, Color::WHITE);
        c.leave_node();
        c.enter_node(2);
        c.fill_rect(r, Color::WHITE);
        c.fill_rect(r, Color::WHITE);
        c.leave_node();
        c.enter_node(3); // emits nothing: span [3, 3)
        c.leave_node();
        let mut list = c.finish();
        let b = *list.spans().iter().find(|s| s.owner == 2).unwrap();
        assert_eq!((b.start, b.end), (1, 3));

        // re-emit B as one command
        let mut sub = RecordingCanvas::new(rwg_geom::Size::new(10.0, 10.0));
        sub.enter_node(2);
        sub.fill_rect(r, Color::WHITE);
        sub.leave_node();
        let sub = sub.finish();
        list.splice_subtree(1..3, sub.cmds(), sub.spans());

        let owners: Vec<u64> = list.spans().iter().map(|s| s.owner).collect();
        assert!(
            owners.contains(&3),
            "C's empty span survives: {:?}",
            list.spans()
        );
        let cs = list.spans().iter().find(|s| s.owner == 3).unwrap();
        assert_eq!((cs.start, cs.end), (2, 2), "and moves with the shorter B");
        assert_eq!(owners.iter().filter(|&&o| o == 2).count(), 1, "B once");
    }

    #[test]
    fn splice_keeps_an_ancestor_that_drew_nothing_of_its_own() {
        // A (drew nothing itself) holds B: both span [0, 2). Re-emitting B
        // keeps A, which can then be re-emitted in turn.
        let mut c = RecordingCanvas::new(rwg_geom::Size::new(10.0, 10.0));
        let r = Rect::new(0.0, 0.0, 1.0, 1.0);
        c.enter_node(1);
        c.enter_node(2);
        c.fill_rect(r, Color::WHITE);
        c.fill_rect(r, Color::WHITE);
        c.leave_node();
        c.leave_node();
        let mut list = c.finish();
        let mut sub = RecordingCanvas::new(rwg_geom::Size::new(10.0, 10.0));
        sub.enter_node(2);
        sub.fill_rect(r, Color::BLACK);
        sub.leave_node();
        let sub = sub.finish();
        list.splice_subtree(0..2, sub.cmds(), sub.spans());
        let spans: Vec<(u64, u32, u32)> = list
            .spans()
            .iter()
            .map(|s| (s.owner, s.start, s.end))
            .collect();
        assert_eq!(spans, vec![(2, 0, 1), (1, 0, 1)]);
    }

    use super::*;
    use rwg_geom::size;

    #[test]
    fn image_slots_follow_clips_transforms_and_recover_from_deep_nesting() {
        let image = ImageHandle(std::sync::Arc::new(DecodedImage {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        }));
        let rect = Rect::new(1.0, 1.0, 10.0, 10.0);
        let mut c = RecordingCanvas::new(size(100.0, 100.0));
        c.push_transform(Affine::translate(5.0, 7.0));
        c.push_clip_rect(Rect::new(0.0, 0.0, 4.0, 4.0), Corners::ZERO);
        c.push_opacity(0.5);
        c.draw_image(rect, image.clone(), 0.8, true);
        c.pop_opacity();
        c.pop_clip();
        c.pop_transform();
        // Overflow cannot drop images or silently underestimate their damage.
        for _ in 0..DAMAGE_DEPTH + 1 {
            c.push_transform(Affine::translate(1.0, 0.0));
        }
        c.draw_image(rect, image.clone(), 1.0, false);
        c.pop_transform();
        c.draw_image(rect, image.clone(), 1.0, false);
        c.pop_transform();
        c.draw_image(rect, image.clone(), 1.0, false);
        for _ in 0..DAMAGE_DEPTH - 1 {
            c.pop_transform();
        }
        c.draw_image(rect, image.clone(), 1.0, false);
        let list = c.finish();
        let mut bounds = Vec::new();
        list.visit_images(|slot, actual, damage| {
            assert!(matches!(list.cmds()[slot], DrawCmd::Image { .. }));
            assert!(std::sync::Arc::ptr_eq(&actual.0, &image.0));
            bounds.push(damage);
        });
        assert_eq!(
            bounds,
            [
                Some(Rect::new(6.0, 8.0, 3.0, 3.0)),
                None,
                None,
                Some(Rect::new(32.0, 1.0, 10.0, 10.0)),
                Some(rect)
            ]
        );
    }

    #[test]
    fn materials_are_where_the_list_puts_them() {
        // ADR-0271: through a transform, cut by a clip, under an opacity
        let none = list(|c| fill(c, 0.0, 10.0));
        assert!(none.materials().is_empty());
        let l = list(|c| {
            c.material(
                Rect::new(0.0, 0.0, 10.0, 20.0),
                Corners::uniform(3.0),
                "sidebar",
            );
            c.push_transform(Affine::translate(5.0, 7.0));
            c.push_clip_rect(Rect::new(0.0, 0.0, 4.0, 4.0), Corners::ZERO);
            c.push_opacity(0.5);
            c.material(
                Rect::new(1.0, 1.0, 10.0, 10.0),
                Corners::ZERO,
                "mica hud-window",
            );
            c.pop_opacity();
            c.pop_clip();
            c.pop_transform();
            c.material(Rect::new(0.0, 30.0, 1.0, 1.0), Corners::ZERO, "menu");
        });
        let got = l.materials();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].rect, Rect::new(0.0, 0.0, 10.0, 20.0));
        assert_eq!(got[0].corners, Corners::uniform(3.0));
        assert_eq!((got[0].clip, got[0].in_opacity), (None, false));
        assert_eq!(got[1].rect, Rect::new(6.0, 8.0, 10.0, 10.0));
        assert_eq!(got[1].clip, Some(Rect::new(5.0, 7.0, 4.0, 4.0)));
        assert!(got[1].in_opacity);
        assert_eq!(&*got[1].names, "mica hud-window");
        assert_eq!(
            (got[2].clip, got[2].in_opacity),
            (None, false),
            "all popped"
        );
    }

    #[test]
    fn records_and_replays() {
        let mut c = RecordingCanvas::new(size(100.0, 100.0));
        c.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::WHITE);
        c.push_clip_rect(Rect::new(1.0, 1.0, 8.0, 8.0), Corners::ZERO);
        c.fill_round_rect(
            Rect::new(2.0, 2.0, 4.0, 4.0),
            Corners::uniform(2.0),
            Color::BLACK,
        );
        c.pop_clip();
        let list = c.finish();
        assert_eq!(list.len(), 4);

        // replay into a second recorder -> identical list
        let mut c2 = RecordingCanvas::new(size(100.0, 100.0));
        list.replay(&mut c2);
        assert_eq!(c2.finish(), list);

        // `&DisplayList` iterates its commands by reference
        assert_eq!((&list).into_iter().count(), 4);
    }

    #[test]
    fn caption_replay_keeps_control_fills() {
        let mut source = RecordingCanvas::new(size(100.0, 40.0));
        // A hover overlay and a selection/caret are content, not CSS backgrounds.
        source.fill_rect(Rect::new(0.0, 0.0, 36.0, 32.0), Color::rgba(0, 0, 0, 24));
        source.fill_round_rect(
            Rect::new(3.0, 3.0, 10.0, 10.0),
            Corners::uniform(2.0),
            Color::WHITE,
        );
        let list = source.finish();
        let mut target = RecordingCanvas::new(size(100.0, 40.0));
        list.replay_range_no_fill(&mut target, 0..list.len());
        assert_eq!(
            target.finish(),
            list,
            "caption replay must preserve control content"
        );
    }

    #[test]
    fn replay_range_no_fill_skips_only_fills() {
        // rwg-win's type=system caption punch (ADR-0058 point 10): after a
        // rect is cleared to transparent, a subtree's own foreground
        // content must redraw on top of it without its background
        // reappearing.
        let mut c = RecordingCanvas::new(size(100.0, 100.0));
        c.enter_node(1);
        c.begin_background();
        c.fill_rect(Rect::new(0.0, 0.0, 50.0, 20.0), Color::BLACK); // background -- must be skipped
        c.fill_round_rect(
            Rect::new(0.0, 0.0, 50.0, 20.0),
            Corners::uniform(2.0),
            Color::BLACK,
        ); // also a fill -- skipped
        c.end_background();
        c.draw_glyphs(Point::new(2.0, 2.0), &[], Color::WHITE); // foreground -- must survive
        c.stroke_border(
            Rect::new(0.0, 0.0, 50.0, 20.0),
            Corners::ZERO,
            &BorderSpec::default(),
        ); // foreground -- must survive
        c.leave_node();
        let list = c.finish();
        let span = list.spans()[0];
        assert_eq!((span.start, span.end), (0, 4));

        let mut out = RecordingCanvas::new(size(100.0, 100.0));
        list.replay_range_no_fill(&mut out, span.start as usize..span.end as usize);
        let replayed = out.finish();
        assert_eq!(
            replayed.len(),
            2,
            "only the two non-fill commands: {replayed:?}"
        );
        assert!(
            replayed
                .cmds()
                .iter()
                .all(|c| !matches!(c, DrawCmd::FillRect { .. } | DrawCmd::FillRoundRect { .. })),
            "no fill command should survive: {replayed:?}"
        );
    }

    #[test]
    fn node_spans_nest_and_splice() {
        let mut c = RecordingCanvas::new(size(100.0, 100.0));
        c.enter_node(1); // parent
        c.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::WHITE); // 0
        c.enter_node(2); // child A
        c.fill_rect(Rect::new(1.0, 1.0, 2.0, 2.0), Color::BLACK); // 1
        c.leave_node();
        c.enter_node(3); // child B
        c.fill_rect(Rect::new(4.0, 4.0, 2.0, 2.0), Color::BLACK); // 2
        c.fill_rect(Rect::new(4.0, 6.0, 2.0, 2.0), Color::BLACK); // 3
        c.leave_node();
        c.leave_node();
        let mut list = c.finish();
        assert_eq!(list.len(), 4);
        // post-order: A(1..2), B(2..4), parent(0..4)
        let span = |o| *list.spans().iter().find(|s| s.owner == o).unwrap();
        assert_eq!((span(2).start, span(2).end), (1, 2));
        assert_eq!((span(3).start, span(3).end), (2, 4));
        assert_eq!((span(1).start, span(1).end), (0, 4));

        // replace child B (2 cmds) with one cmd
        let b = span(3);
        list.splice_subtree(
            b.start as usize..b.end as usize,
            &[DrawCmd::FillRect {
                rect: Rect::new(0.0, 0.0, 1.0, 1.0),
                color: Color::WHITE,
            }],
            &[NodeSpan {
                owner: 3,
                start: 0,
                end: 1,
            }],
        );
        assert_eq!(list.len(), 3);
        let span = |o| *list.spans().iter().find(|s| s.owner == o).unwrap();
        assert_eq!((span(3).start, span(3).end), (2, 3)); // B shrank
        assert_eq!((span(2).start, span(2).end), (1, 2)); // A unmoved
        assert_eq!((span(1).start, span(1).end), (0, 3)); // parent end shifted -1
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "pop_Transform without a matching push")]
    fn mismatched_push_pop_kind_panics_in_debug() {
        let mut c = RecordingCanvas::new(size(10.0, 10.0));
        c.push_clip_rect(Rect::ZERO, Corners::ZERO);
        c.pop_transform(); // wrong kind
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "1 frame(s) still open")]
    fn unbalanced_finish_panics_in_debug() {
        let mut c = RecordingCanvas::new(size(10.0, 10.0));
        c.push_opacity(0.5);
        let _ = c.finish();
    }

    #[test]
    fn corners_clamp() {
        let c = Corners::uniform(100.0).clamped_to(Rect::new(0.0, 0.0, 20.0, 40.0));
        assert_eq!(c.tl, 10.0);
    }

    #[test]
    fn corners_and_border_helpers() {
        assert!(Corners::ZERO.is_zero());
        assert!(!Corners::uniform(1.0).is_zero());
        assert_eq!(
            Corners::uniform(3.0),
            Corners {
                tl: 3.0,
                tr: 3.0,
                br: 3.0,
                bl: 3.0
            }
        );
        let empty = BorderSpec::default();
        assert!(empty.is_empty());
        let b = BorderSpec {
            widths: Edges {
                top: 2.0,
                ..Edges::ZERO
            },
            color_top: Color::BLACK,
            ..Default::default()
        };
        assert!(!b.is_empty());
    }

    fn test_run() -> TextRun {
        TextRun {
            text: "hi".into(),
            font_family: "sans".into(),
            font_size: 12.0,
            font_weight: 400,
            italic: false,
            color: Color::BLACK,
            letter_spacing: 0.0,
            wrap_width: None,
            align: 0,
            line_height: 14.0,
            underline: false,
            line_through: false,
        }
    }

    #[test]
    fn every_canvas_op_records_and_replays_identically() {
        for background in [false, true] {
            let mut c = RecordingCanvas::new(size(50.0, 50.0));
            if background {
                c.begin_background();
            }
            assert_eq!(c.size(), size(50.0, 50.0));
            c.fill_rect(Rect::new(0.0, 0.0, 5.0, 5.0), Color::WHITE);
            c.fill_round_rect(
                Rect::new(0.0, 0.0, 5.0, 5.0),
                Corners::uniform(1.0),
                Color::BLACK,
            );
            let bs = BorderSpec {
                widths: Edges {
                    left: 1.0,
                    ..Edges::ZERO
                },
                color_left: Color::BLACK,
                ..Default::default()
            };
            c.stroke_border(Rect::new(0.0, 0.0, 5.0, 5.0), Corners::ZERO, &bs);
            c.box_shadow(
                Rect::new(0.0, 0.0, 5.0, 5.0),
                Corners::ZERO,
                Color::BLACK,
                Point::new(1.0, 1.0),
                2.0,
                0.0,
                false,
            );
            c.draw_text(Point::new(1.0, 1.0), &test_run());
            c.draw_glyphs(Point::new(1.0, 9.0), &test_glyph_runs(), Color::BLACK);
            let img = ImageHandle(std::sync::Arc::new(DecodedImage {
                width: 1,
                height: 1,
                rgba: vec![255, 0, 0, 255],
            }));
            c.draw_image(Rect::new(0.0, 0.0, 4.0, 4.0), img, 0.9, true);
            c.fill_gradient(
                Rect::new(0.0, 0.0, 5.0, 5.0),
                Corners::ZERO,
                &Gradient::Linear {
                    angle_deg: 180.0,
                    corner: None,
                    stops: vec![
                        GradientStop {
                            offset: 0.0,
                            color: Color::WHITE,
                        },
                        GradientStop {
                            offset: 1.0,
                            color: Color::BLACK,
                        },
                    ],
                },
            );
            c.material(
                Rect::new(0.0, 0.0, 5.0, 5.0),
                Corners::uniform(2.0),
                "sidebar",
            );
            c.draw_decoration_line(DecorationLine {
                p0: Point::new(0.0, 10.0),
                p1: Point::new(5.0, 10.0),
                thickness: 1.0,
                color: Color::BLACK,
                style: LineStyle::Wavy,
                wave_amplitude: None,
                wave_wavelength: None,
            });
            c.push_clip_rect(Rect::new(0.0, 0.0, 5.0, 5.0), Corners::ZERO);
            c.push_opacity(0.5);
            c.push_transform(rwg_geom::Affine::translate(1.0, 2.0));
            c.pop_transform();
            c.pop_opacity();
            c.pop_clip();

            if background {
                c.end_background();
            }
            let list = c.finish();
            assert_eq!(
                list.iter().filter(|c| c.is_background()).count(),
                if background { 6 } else { 0 }
            );
            assert_eq!(list.len(), 16);
            assert!(!list.is_empty());

            let mut c2 = RecordingCanvas::new(size(50.0, 50.0));
            list.replay(&mut c2);
            assert_eq!(c2.finish(), list);
            let mut foreground = RecordingCanvas::new(size(50.0, 50.0));
            list.replay_range_foreground(&mut foreground, 0..list.len());
            assert_eq!(foreground.finish().len(), if background { 10 } else { 16 });
        }
    }

    fn test_glyph_runs() -> Vec<GlyphRun> {
        vec![GlyphRun {
            face: FontFace(std::sync::Arc::new(())),
            em: 16.0,
            glyphs: vec![
                Glyph {
                    id: 4,
                    advance: 8.0,
                    dx: 0.0,
                    dy: 0.0,
                    cluster: 0,
                },
                Glyph {
                    id: 5,
                    advance: 7.5,
                    dx: 0.0,
                    dy: 0.0,
                    cluster: 1,
                },
            ],
        }]
    }

    #[test]
    fn glyph_runs_record_replay_and_compare() {
        let runs = test_glyph_runs();
        assert_eq!(runs[0].width(), 15.5);

        let mut c = RecordingCanvas::new(size(40.0, 20.0));
        c.draw_glyphs(Point::new(2.0, 14.0), &runs, Color::BLACK);
        let list = c.finish();
        match &list.cmds()[0] {
            DrawCmd::Glyphs {
                origin,
                runs: r,
                color,
            } => {
                assert_eq!(*origin, Point::new(2.0, 14.0));
                assert_eq!(*color, Color::BLACK);
                assert_eq!(r, &runs);
            }
            other => panic!("expected Glyphs, got {other:?}"),
        }

        // replay reproduces the list; a different face (ptr) compares unequal
        let mut c2 = RecordingCanvas::new(size(40.0, 20.0));
        list.replay(&mut c2);
        assert_eq!(c2.finish(), list);

        let mut other = test_glyph_runs();
        other[0].face = FontFace(std::sync::Arc::new(()));
        assert_ne!(other, runs, "distinct face Arcs are not equal");
    }

    #[test]
    fn reset_clears_and_into_parts_round_trips() {
        let mut c = RecordingCanvas::new(size(10.0, 10.0));
        c.fill_rect(Rect::ZERO, Color::WHITE);
        assert_eq!(c.list().len(), 1);
        c.reset(size(20.0, 30.0));
        assert!(c.list().is_empty());
        assert_eq!(c.size(), size(20.0, 30.0));

        c.enter_node(9);
        c.fill_rect(Rect::ZERO, Color::BLACK);
        c.leave_node();
        let list = c.finish();
        let (cmds, spans) = list.clone().into_parts();
        assert_eq!(cmds.len(), 1);
        assert_eq!(spans[0].owner, 9);
        assert_eq!(list.into_cmds().len(), 1);
    }
}
