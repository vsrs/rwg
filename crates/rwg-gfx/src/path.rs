//! Vector paths (ADR-0273): straight and curved segments that a canvas
//! fills or strokes - a plot's line, a control's own glyph, and later an
//! inline SVG's shapes.
//!
//! A [`Path`] is lines and quadratic / cubic Bezier curves: what Direct2D's
//! geometry sinks and CoreGraphics' paths both take as they are. An arc
//! (SVG's `A`, or by centre and angles) becomes cubic curves as it is
//! added, a quarter turn at most each, so every backend draws the same
//! curves and the bounds come from the same points.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;

use rwg_geom::{Edges, Point, Rect};

/// One step of a [`Path`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathEl {
    /// starts a subpath
    MoveTo(Point),
    LineTo(Point),
    /// control point, end
    QuadTo(Point, Point),
    /// two control points, end
    CubicTo(Point, Point, Point),
    /// back to the subpath's start
    Close,
}

/// Which parts of a path a fill covers: SVG's `fill-rule`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FillRule {
    /// where the winding number isn't zero
    #[default]
    NonZero,
    /// where it's odd
    EvenOdd,
}

/// How two stroked segments meet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineJoin {
    /// pointed, cut to a bevel past [`Stroke::miter_limit`]
    #[default]
    Miter,
    Round,
    Bevel,
}

/// How an open stroke ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineCap {
    /// at the end point
    #[default]
    Butt,
    Round,
    /// half the width past the end point
    Square,
}

/// How a path is stroked. Made by [`Stroke::new`] and its setters, so that
/// fields can be added (dashes) without breaking callers.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Stroke {
    pub width: f32,
    pub join: LineJoin,
    pub cap: LineCap,
    /// the longest a miter join reaches, in half widths: SVG's
    /// `stroke-miterlimit`, 4 by default
    pub miter_limit: f32,
}

impl Stroke {
    pub fn new(width: f32) -> Stroke {
        Stroke {
            width,
            join: LineJoin::Miter,
            cap: LineCap::Butt,
            miter_limit: 4.0,
        }
    }
    pub fn join(mut self, join: LineJoin) -> Stroke {
        self.join = join;
        self
    }
    pub fn cap(mut self, cap: LineCap) -> Stroke {
        self.cap = cap;
        self
    }
    pub fn miter_limit(mut self, limit: f32) -> Stroke {
        self.miter_limit = limit.max(1.0);
        self
    }

    /// How far the stroke may reach past the path's points.
    pub fn reach(&self) -> f32 {
        let half = self.width.max(0.0) / 2.0;
        let join = match self.join {
            LineJoin::Miter => half * self.miter_limit,
            LineJoin::Round | LineJoin::Bevel => half,
        };
        let cap = match self.cap {
            LineCap::Square => half * std::f32::consts::SQRT_2,
            LineCap::Butt | LineCap::Round => half,
        };
        join.max(cap)
    }
}

/// An immutable path; clones share its steps.
#[derive(Clone, Debug)]
pub struct Path {
    els: Rc<[PathEl]>,
    bounds: Rect,
}

impl PartialEq for Path {
    fn eq(&self, other: &Path) -> bool {
        Rc::ptr_eq(&self.els, &other.els) || self.els == other.els
    }
}

impl Path {
    /// Straight lines through `points`, open.
    pub fn polyline(points: &[Point]) -> Path {
        let mut b = PathBuilder::new();
        for &p in points {
            b.line_to(p);
        }
        b.build()
    }

    pub fn elements(&self) -> &[PathEl] {
        &self.els
    }

    pub fn is_empty(&self) -> bool {
        self.els.is_empty()
    }

    /// A rect holding the whole path: its points and control points (a
    /// curve stays inside its control points' hull).
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// Where filling or stroking it with `stroke` may paint.
    pub fn ink(&self, stroke: Option<&Stroke>) -> Rect {
        if self.els.is_empty() {
            return Rect::ZERO;
        }
        let reach = stroke.map_or(0.0, Stroke::reach) + 1.0;
        self.bounds.inflate(Edges::all(reach))
    }
}

/// Builds a [`Path`]. A segment with no current point starts a subpath
/// where it would have ended (as SVG's would after a `M` there).
#[derive(Clone, Debug, Default)]
pub struct PathBuilder {
    els: Vec<PathEl>,
    start: Option<Point>,
    current: Option<Point>,
}

impl PathBuilder {
    pub fn new() -> PathBuilder {
        PathBuilder::default()
    }

    /// The end of the last segment, if any.
    pub fn current(&self) -> Option<Point> {
        self.current
    }

    pub fn move_to(&mut self, p: Point) -> &mut PathBuilder {
        self.els.push(PathEl::MoveTo(p));
        self.start = Some(p);
        self.current = Some(p);
        self
    }

    /// Opens a subpath at `to` when there's no current point; true if it
    /// did (the segment then has nothing to draw).
    fn ensure(&mut self, to: Point) -> bool {
        if self.current.is_none() {
            self.move_to(to);
            return true;
        }
        false
    }

    pub fn line_to(&mut self, p: Point) -> &mut PathBuilder {
        if !self.ensure(p) {
            self.els.push(PathEl::LineTo(p));
            self.current = Some(p);
        }
        self
    }

    pub fn quad_to(&mut self, c: Point, p: Point) -> &mut PathBuilder {
        if !self.ensure(p) {
            self.els.push(PathEl::QuadTo(c, p));
            self.current = Some(p);
        }
        self
    }

    pub fn cubic_to(&mut self, c1: Point, c2: Point, p: Point) -> &mut PathBuilder {
        if !self.ensure(p) {
            self.els.push(PathEl::CubicTo(c1, c2, p));
            self.current = Some(p);
        }
        self
    }

    /// An elliptical arc to `end`, as SVG's `A`: radii `rx` / `ry`, the
    /// ellipse turned by `x_rotation` (radians), the larger or the smaller
    /// of the two arcs, clockwise on screen (`sweep`) or not. Radii too
    /// small to reach `end` grow until they do; a zero radius draws a line.
    pub fn arc_to(
        &mut self,
        rx: f32,
        ry: f32,
        x_rotation: f32,
        large_arc: bool,
        sweep: bool,
        end: Point,
    ) -> &mut PathBuilder {
        let Some(from) = self.current else {
            return self.move_to(end);
        };
        if from == end {
            return self;
        }
        let (mut rx, mut ry) = (rx.abs(), ry.abs());
        if rx == 0.0 || ry == 0.0 {
            return self.line_to(end);
        }
        // SVG 1.1 appendix F.6.5: the endpoints to the centre and angles
        let (sin, cos) = x_rotation.sin_cos();
        let (hx, hy) = ((from.x - end.x) / 2.0, (from.y - end.y) / 2.0);
        let x1 = cos * hx + sin * hy;
        let y1 = -sin * hx + cos * hy;
        let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
        if lambda > 1.0 {
            let s = lambda.sqrt();
            rx *= s;
            ry *= s;
        }
        let (rx2, ry2, x12, y12) = (rx * rx, ry * ry, x1 * x1, y1 * y1);
        let num = (rx2 * ry2 - rx2 * y12 - ry2 * x12).max(0.0);
        let den = rx2 * y12 + ry2 * x12;
        let mut k = if den > 0.0 { (num / den).sqrt() } else { 0.0 };
        if large_arc == sweep {
            k = -k;
        }
        let (cx1, cy1) = (k * rx * y1 / ry, -k * ry * x1 / rx);
        let center = Point::new(
            cos * cx1 - sin * cy1 + (from.x + end.x) / 2.0,
            sin * cx1 + cos * cy1 + (from.y + end.y) / 2.0,
        );
        let angle =
            |ux: f32, uy: f32, vx: f32, vy: f32| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        let (ux, uy) = ((x1 - cx1) / rx, (y1 - cy1) / ry);
        let (vx, vy) = ((-x1 - cx1) / rx, (-y1 - cy1) / ry);
        let start = angle(1.0, 0.0, ux, uy);
        let mut delta = angle(ux, uy, vx, vy);
        if !sweep && delta > 0.0 {
            delta -= TAU;
        } else if sweep && delta < 0.0 {
            delta += TAU;
        }
        self.ellipse(center, rx, ry, x_rotation, start, delta, Some(end))
    }

    /// A circular arc around `center`: from `start_angle` turning by
    /// `sweep_angle` (radians, clockwise on screen when positive; a full
    /// turn or more is a circle). A line joins it to the current point, or
    /// it starts a subpath.
    pub fn arc(
        &mut self,
        center: Point,
        radius: f32,
        start_angle: f32,
        sweep_angle: f32,
    ) -> &mut PathBuilder {
        let r = radius.abs();
        let (s, c) = start_angle.sin_cos();
        let from = Point::new(center.x + r * c, center.y + r * s);
        self.line_to(from);
        if r == 0.0 || sweep_angle == 0.0 {
            return self;
        }
        let sweep = sweep_angle.clamp(-TAU, TAU);
        self.ellipse(center, r, r, 0.0, start_angle, sweep, None)
    }

    /// Cubic curves along the ellipse from angle `start` by `delta`, a
    /// quarter turn at most each; the last one ends exactly at `end` when
    /// given.
    #[allow(clippy::too_many_arguments)]
    fn ellipse(
        &mut self,
        center: Point,
        rx: f32,
        ry: f32,
        rotation: f32,
        start: f32,
        delta: f32,
        end: Option<Point>,
    ) -> &mut PathBuilder {
        let (sin, cos) = rotation.sin_cos();
        let at = |x: f32, y: f32| {
            let (x, y) = (x * rx, y * ry);
            Point::new(center.x + cos * x - sin * y, center.y + sin * x + cos * y)
        };
        let n = (delta.abs() / FRAC_PI_2 - 1e-4).ceil().max(1.0) as usize;
        let step = delta / n as f32;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let mut a = start;
        for i in 0..n {
            let b = if i + 1 == n { start + delta } else { a + step };
            let (sa, ca) = a.sin_cos();
            let (sb, cb) = b.sin_cos();
            let p = match end {
                Some(e) if i + 1 == n => e,
                _ => at(cb, sb),
            };
            self.cubic_to(
                at(ca - k * sa, sa + k * ca),
                at(cb + k * sb, sb - k * cb),
                p,
            );
            a = b;
        }
        self
    }

    pub fn close(&mut self) -> &mut PathBuilder {
        if self.current.is_some() {
            self.els.push(PathEl::Close);
            self.current = self.start;
        }
        self
    }

    /// The path so far; the builder starts over.
    pub fn build(&mut self) -> Path {
        let els: Rc<[PathEl]> = std::mem::take(&mut self.els).into();
        self.start = None;
        self.current = None;
        let mut pts = els.iter().flat_map(|el| {
            let (a, b, c) = match *el {
                PathEl::MoveTo(p) | PathEl::LineTo(p) => (Some(p), None, None),
                PathEl::QuadTo(c, p) => (Some(c), Some(p), None),
                PathEl::CubicTo(c1, c2, p) => (Some(c1), Some(c2), Some(p)),
                PathEl::Close => (None, None, None),
            };
            [a, b, c].into_iter().flatten()
        });
        let bounds = match pts.next() {
            None => Rect::ZERO,
            Some(p) => {
                let (mut l, mut t, mut r, mut b) = (p.x, p.y, p.x, p.y);
                for p in pts {
                    l = l.min(p.x);
                    t = t.min(p.y);
                    r = r.max(p.x);
                    b = b.max(p.y);
                }
                Rect::from_ltrb(l, t, r, b)
            }
        };
        Path { els, bounds }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn near(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3
    }

    /// Every point the path's curves pass through, sampled.
    fn samples(path: &Path) -> Vec<Point> {
        let mut out = Vec::new();
        let mut cur = Point::new(0.0, 0.0);
        for el in path.elements() {
            match *el {
                PathEl::MoveTo(p) | PathEl::LineTo(p) => {
                    out.push(p);
                    cur = p;
                }
                PathEl::CubicTo(c1, c2, p) => {
                    for i in 1..=16 {
                        let t = i as f32 / 16.0;
                        let u = 1.0 - t;
                        let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                        out.push(Point::new(
                            w[0] * cur.x + w[1] * c1.x + w[2] * c2.x + w[3] * p.x,
                            w[0] * cur.y + w[1] * c1.y + w[2] * c2.y + w[3] * p.y,
                        ));
                    }
                    cur = p;
                }
                PathEl::QuadTo(_, p) => cur = p,
                PathEl::Close => {}
            }
        }
        out
    }

    #[test]
    fn a_polyline_is_a_move_then_lines() {
        let p = Path::polyline(&[
            Point::new(0.0, 0.0),
            Point::new(10.0, 5.0),
            Point::new(4.0, -2.0),
        ]);
        assert_eq!(
            p.elements(),
            &[
                PathEl::MoveTo(Point::new(0.0, 0.0)),
                PathEl::LineTo(Point::new(10.0, 5.0)),
                PathEl::LineTo(Point::new(4.0, -2.0)),
            ]
        );
        assert_eq!(p.bounds(), Rect::from_ltrb(0.0, -2.0, 10.0, 5.0));
        assert!(Path::polyline(&[]).is_empty());
    }

    #[test]
    fn paths_are_equal_by_their_steps() {
        let a = Path::polyline(&[Point::new(0.0, 0.0), Point::new(1.0, 1.0)]);
        let b = Path::polyline(&[Point::new(0.0, 0.0), Point::new(1.0, 1.0)]);
        let c = Path::polyline(&[Point::new(0.0, 0.0), Point::new(1.0, 2.0)]);
        assert_eq!(a, a.clone());
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn close_returns_to_the_subpaths_start() {
        let mut b = PathBuilder::new();
        b.move_to(Point::new(1.0, 1.0))
            .line_to(Point::new(5.0, 1.0))
            .close();
        assert_eq!(b.current(), Some(Point::new(1.0, 1.0)));
        assert_eq!(b.build().elements().last(), Some(&PathEl::Close));
        // nothing to close: no step
        assert!(PathBuilder::new().close().build().is_empty());
    }

    #[test]
    fn a_half_circle_arc_stays_on_the_circle() {
        let mut b = PathBuilder::new();
        b.move_to(Point::new(0.0, 0.0))
            .arc_to(10.0, 10.0, 0.0, false, true, Point::new(20.0, 0.0));
        let path = b.build();
        // two quarter turns
        assert_eq!(path.elements().len(), 3);
        for p in samples(&path) {
            let r = (p - Point::new(10.0, 0.0)).distance_to(Point::new(0.0, 0.0));
            assert!((r - 10.0).abs() < 0.01, "{p:?} at {r}");
            // clockwise on screen from the left end: through the top
            assert!(p.y <= 1e-3, "{p:?}");
        }
        assert!(near(*samples(&path).last().unwrap(), Point::new(20.0, 0.0)));
    }

    #[test]
    fn sweep_and_large_arc_pick_one_of_four_arcs() {
        // the four arcs of radius 10 from (0,0) to (10,10): centres (10,0)
        // and (0,10); measure where each one's middle is
        let mid = |large, sweep| {
            let mut b = PathBuilder::new();
            b.move_to(Point::new(0.0, 0.0)).arc_to(
                10.0,
                10.0,
                0.0,
                large,
                sweep,
                Point::new(10.0, 10.0),
            );
            let s = samples(&b.build());
            s[s.len() / 2]
        };
        // small, clockwise: around (0,10), bulging up-right
        let p = mid(false, true);
        assert!(p.x > 5.0 && p.y < 5.0, "{p:?}");
        // small, counter-clockwise: around (10,0), bulging down-left
        let p = mid(false, false);
        assert!(p.x < 5.0 && p.y > 5.0, "{p:?}");
        // the large ones go the long way round: clockwise round (10,0)
        // over its top, counter-clockwise round (0,10) under its bottom
        let p = mid(true, true);
        assert!(p.x > 10.0 && p.y < 0.0, "{p:?}");
        let p = mid(true, false);
        assert!(p.x < 0.0 && p.y > 10.0, "{p:?}");
    }

    #[test]
    fn radii_too_small_grow_to_reach_the_end() {
        let mut b = PathBuilder::new();
        b.move_to(Point::new(0.0, 0.0))
            .arc_to(1.0, 1.0, 0.0, false, true, Point::new(20.0, 0.0));
        for p in samples(&b.build()) {
            let r = (p - Point::new(10.0, 0.0)).distance_to(Point::new(0.0, 0.0));
            assert!((r - 10.0).abs() < 0.01, "{p:?}");
        }
    }

    #[test]
    fn a_turned_ellipse_keeps_its_shape() {
        // an ellipse 20 by 10 turned a quarter: 10 wide, 20 high; from its
        // top to its bottom
        let mut b = PathBuilder::new();
        b.move_to(Point::new(0.0, -20.0)).arc_to(
            20.0,
            10.0,
            FRAC_PI_2,
            false,
            true,
            Point::new(0.0, 20.0),
        );
        for p in samples(&b.build()) {
            let e = (p.x / 10.0).powi(2) + (p.y / 20.0).powi(2);
            assert!((e - 1.0).abs() < 0.01, "{p:?} {e}");
            assert!(p.x >= -1e-3, "clockwise from the top: the right half");
        }
    }

    #[test]
    fn degenerate_arcs() {
        // zero radius: a line
        let mut b = PathBuilder::new();
        b.move_to(Point::new(0.0, 0.0))
            .arc_to(0.0, 5.0, 0.0, false, true, Point::new(3.0, 4.0));
        assert_eq!(
            b.build().elements()[1],
            PathEl::LineTo(Point::new(3.0, 4.0))
        );
        // to where it is: nothing
        b.move_to(Point::new(1.0, 1.0))
            .arc_to(5.0, 5.0, 0.0, false, true, Point::new(1.0, 1.0));
        assert_eq!(b.build().elements().len(), 1);
        // with no current point: it starts there
        let p = PathBuilder::new()
            .arc_to(5.0, 5.0, 0.0, false, true, Point::new(2.0, 2.0))
            .build();
        assert_eq!(p.elements(), &[PathEl::MoveTo(Point::new(2.0, 2.0))]);
    }

    #[test]
    fn a_full_circle_is_four_quarters() {
        let path = PathBuilder::new()
            .arc(Point::new(5.0, 5.0), 5.0, 0.0, 2.0 * PI)
            .build();
        assert_eq!(path.elements().len(), 5, "a move and four curves");
        for p in samples(&path) {
            assert!((p.distance_to(Point::new(5.0, 5.0)) - 5.0).abs() < 0.01);
        }
        let b = path.bounds();
        assert!(b.x > -1.0 && b.right() < 11.0, "{b:?}");
        // more than a turn is a turn
        let more = PathBuilder::new()
            .arc(Point::new(5.0, 5.0), 5.0, 0.0, 3.0 * PI)
            .build();
        assert_eq!(more, path);
    }

    #[test]
    fn an_arc_by_angles_joins_the_current_point() {
        let path = PathBuilder::new()
            .move_to(Point::new(0.0, 0.0))
            .arc(Point::new(10.0, 0.0), 2.0, PI, -FRAC_PI_2)
            .build();
        let PathEl::LineTo(to) = path.elements()[1] else {
            panic!("{:?}", path.elements())
        };
        assert!(near(to, Point::new(8.0, 0.0)), "{to:?}");
        // a quarter turn counter-clockwise on screen from the left: to the
        // bottom (y grows downwards)
        let end = *samples(&path).last().unwrap();
        assert!(near(end, Point::new(10.0, 2.0)), "{end:?}");
    }

    /// The smaller parts of the builder: a quadratic curve and its control
    /// point in the bounds; an arc of no radius or no sweep is only the
    /// line to where it would start; an empty path paints nowhere; a
    /// miter limit under 1 is 1.
    #[test]
    fn quads_empty_paths_and_limits() {
        let q = PathBuilder::new()
            .move_to(Point::new(0.0, 0.0))
            .quad_to(Point::new(5.0, -10.0), Point::new(10.0, 0.0))
            .build();
        assert_eq!(
            q.elements()[1],
            PathEl::QuadTo(Point::new(5.0, -10.0), Point::new(10.0, 0.0))
        );
        assert_eq!(q.bounds(), Rect::from_ltrb(0.0, -10.0, 10.0, 0.0));
        // with no current point, a quad starts the subpath where it ends
        let q = PathBuilder::new()
            .quad_to(Point::new(1.0, 1.0), Point::new(2.0, 2.0))
            .build();
        assert_eq!(q.elements(), &[PathEl::MoveTo(Point::new(2.0, 2.0))]);

        for (r, sweep) in [(0.0, PI), (5.0, 0.0)] {
            let a = PathBuilder::new()
                .move_to(Point::new(0.0, 0.0))
                .arc(Point::new(10.0, 0.0), r, 0.0, sweep)
                .build();
            assert_eq!(a.elements().len(), 2, "{r} {sweep}: {:?}", a.elements());
            assert!(matches!(a.elements()[1], PathEl::LineTo(_)));
        }

        let empty = PathBuilder::new().build();
        assert!(empty.is_empty());
        assert_eq!(empty.ink(Some(&Stroke::new(4.0))), Rect::ZERO);

        assert_eq!(Stroke::new(1.0).miter_limit(0.5).miter_limit, 1.0);
        assert_eq!(Stroke::new(1.0).miter_limit(10.0).miter_limit, 10.0);
    }

    #[test]
    fn a_strokes_reach() {
        assert_eq!(Stroke::new(2.0).reach(), 4.0, "a miter: 4 half widths");
        assert_eq!(Stroke::new(2.0).join(LineJoin::Round).reach(), 1.0);
        let sq = Stroke::new(2.0).join(LineJoin::Bevel).cap(LineCap::Square);
        assert!((sq.reach() - std::f32::consts::SQRT_2).abs() < 1e-6);
        let p = Path::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0)]);
        assert_eq!(p.ink(None), Rect::from_ltrb(-1.0, -1.0, 11.0, 1.0));
        assert_eq!(
            p.ink(Some(&Stroke::new(2.0).join(LineJoin::Round))),
            Rect::from_ltrb(-2.0, -2.0, 12.0, 2.0)
        );
    }
}
