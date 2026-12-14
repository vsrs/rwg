//! `rwg-geom` - dependency-free 2D geometry in `f32` device-independent pixels.
//!
//! Hand-rolled `Point` / `Size` / `Rect` / `Edges` / `Affine` (zero deps)
//! instead of `euclid` / `kurbo`, for exact control of the coordinate contract
//! (ADR-0003): **x -> right, y -> down, origin top-left** (screen / D2D
//! convention), angles in radians, clockwise. `kurbo` returns only if a vector
//! path module needs robust curve math.

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![forbid(unsafe_code)]

use std::ops::{Add, AddAssign, Div, Mul, Sub, SubAssign};

/// A 2D point.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

pub const fn pt(x: f32, y: f32) -> Point {
    Point { x, y }
}

impl Point {
    pub const ZERO: Point = Point { x: 0.0, y: 0.0 };

    pub const fn new(x: f32, y: f32) -> Self {
        Point { x, y }
    }
    pub fn to_size(self) -> Size {
        Size {
            w: self.x,
            h: self.y,
        }
    }
    pub fn distance_to(self, o: Point) -> f32 {
        ((self.x - o.x).powi(2) + (self.y - o.y).powi(2)).sqrt()
    }
    pub fn lerp(self, o: Point, t: f32) -> Point {
        Point {
            x: self.x + (o.x - self.x) * t,
            y: self.y + (o.y - self.y) * t,
        }
    }
    pub fn round(self) -> Point {
        Point {
            x: self.x.round(),
            y: self.y.round(),
        }
    }
    /// Both components are finite (not NaN / +/-infinity). Guard external input with this
    /// before feeding it into layout / hit-testing math.
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

impl Add for Point {
    type Output = Point;
    fn add(self, o: Point) -> Point {
        Point {
            x: self.x + o.x,
            y: self.y + o.y,
        }
    }
}
impl Sub for Point {
    type Output = Point;
    fn sub(self, o: Point) -> Point {
        Point {
            x: self.x - o.x,
            y: self.y - o.y,
        }
    }
}
impl AddAssign for Point {
    fn add_assign(&mut self, o: Point) {
        self.x += o.x;
        self.y += o.y;
    }
}
impl SubAssign for Point {
    fn sub_assign(&mut self, o: Point) {
        self.x -= o.x;
        self.y -= o.y;
    }
}
impl Mul<f32> for Point {
    type Output = Point;
    fn mul(self, s: f32) -> Point {
        Point {
            x: self.x * s,
            y: self.y * s,
        }
    }
}

/// A 2D size. Components are expected to be non-negative but this is not enforced.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

pub const fn size(w: f32, h: f32) -> Size {
    Size { w, h }
}

impl Size {
    pub const ZERO: Size = Size { w: 0.0, h: 0.0 };

    pub const fn new(w: f32, h: f32) -> Self {
        Size { w, h }
    }
    pub fn is_empty(self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
    /// Both dimensions are finite (not NaN / +/-infinity).
    pub fn is_finite(self) -> bool {
        self.w.is_finite() && self.h.is_finite()
    }
    /// Clamp negatives to 0. Non-finite dimensions become 0.
    pub fn non_negative(self) -> Size {
        Size {
            w: if self.w.is_finite() {
                self.w.max(0.0)
            } else {
                0.0
            },
            h: if self.h.is_finite() {
                self.h.max(0.0)
            } else {
                0.0
            },
        }
    }
    pub fn area(self) -> f32 {
        self.w * self.h
    }
    pub fn to_point(self) -> Point {
        Point {
            x: self.w,
            y: self.h,
        }
    }
    pub fn max(self, o: Size) -> Size {
        Size {
            w: self.w.max(o.w),
            h: self.h.max(o.h),
        }
    }
    pub fn min(self, o: Size) -> Size {
        Size {
            w: self.w.min(o.w),
            h: self.h.min(o.h),
        }
    }
    pub fn ceil(self) -> Size {
        Size {
            w: self.w.ceil(),
            h: self.h.ceil(),
        }
    }
}

impl Mul<f32> for Size {
    type Output = Size;
    fn mul(self, s: f32) -> Size {
        Size {
            w: self.w * s,
            h: self.h * s,
        }
    }
}
impl Div<f32> for Size {
    type Output = Size;
    fn div(self, s: f32) -> Size {
        Size {
            w: self.w / s,
            h: self.h / s,
        }
    }
}

/// An axis-aligned rectangle stored as origin + size. `w`/`h` may be zero;
/// negative sizes are treated as empty.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    pub const ZERO: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };

    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn from_origin_size(o: Point, s: Size) -> Self {
        Rect {
            x: o.x,
            y: o.y,
            w: s.w,
            h: s.h,
        }
    }
    pub fn from_ltrb(l: f32, t: f32, r: f32, b: f32) -> Self {
        Rect {
            x: l,
            y: t,
            w: r - l,
            h: b - t,
        }
    }

    pub fn origin(self) -> Point {
        Point {
            x: self.x,
            y: self.y,
        }
    }
    pub fn size(self) -> Size {
        Size {
            w: self.w,
            h: self.h,
        }
    }
    pub fn left(self) -> f32 {
        self.x
    }
    pub fn top(self) -> f32 {
        self.y
    }
    pub fn right(self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }
    pub fn center(self) -> Point {
        Point {
            x: self.x + self.w * 0.5,
            y: self.y + self.h * 0.5,
        }
    }
    pub fn is_empty(self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    pub fn intersects(self, o: Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    pub fn intersection(self, o: Rect) -> Option<Rect> {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        if r > x && b > y {
            Some(Rect::from_ltrb(x, y, r, b))
        } else {
            None
        }
    }

    pub fn union(self, o: Rect) -> Rect {
        if self.is_empty() {
            return o;
        }
        if o.is_empty() {
            return self;
        }
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect::from_ltrb(
            x,
            y,
            self.right().max(o.right()),
            self.bottom().max(o.bottom()),
        )
    }

    /// Shrink by per-side insets (positive = inward).
    pub fn deflate(self, e: Edges) -> Rect {
        Rect::from_ltrb(
            self.left() + e.left,
            self.top() + e.top,
            self.right() - e.right,
            self.bottom() - e.bottom,
        )
    }

    /// Grow by per-side outsets.
    pub fn inflate(self, e: Edges) -> Rect {
        Rect::from_ltrb(
            self.left() - e.left,
            self.top() - e.top,
            self.right() + e.right,
            self.bottom() + e.bottom,
        )
    }

    pub fn translate(self, d: Point) -> Rect {
        Rect {
            x: self.x + d.x,
            y: self.y + d.y,
            ..self
        }
    }

    pub fn round(self) -> Rect {
        Rect::from_ltrb(
            self.left().floor(),
            self.top().floor(),
            self.right().ceil(),
            self.bottom().ceil(),
        )
    }
}

/// Per-side quantities: margins, padding, border widths, border-radius pairs
/// collapse elsewhere. All values are independent.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Edges {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Edges {
    pub const ZERO: Edges = Edges {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    };

    pub const fn all(v: f32) -> Self {
        Edges {
            top: v,
            right: v,
            bottom: v,
            left: v,
        }
    }
    pub const fn xy(x: f32, y: f32) -> Self {
        Edges {
            top: y,
            right: x,
            bottom: y,
            left: x,
        }
    }
    pub fn horizontal(self) -> f32 {
        self.left + self.right
    }
    pub fn vertical(self) -> f32 {
        self.top + self.bottom
    }
}

impl Add for Edges {
    type Output = Edges;
    fn add(self, o: Edges) -> Edges {
        Edges {
            top: self.top + o.top,
            right: self.right + o.right,
            bottom: self.bottom + o.bottom,
            left: self.left + o.left,
        }
    }
}

/// 2x3 affine transform, row-major: `[a b tx; c d ty]`.
///
/// `x' = a*x + b*y + tx`, `y' = c*x + d*y + ty`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Default for Affine {
    fn default() -> Self {
        Affine::IDENTITY
    }
}

impl Affine {
    pub const IDENTITY: Affine = Affine {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    pub const fn translate(x: f32, y: f32) -> Self {
        Affine {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            tx: x,
            ty: y,
        }
    }
    pub const fn scale(sx: f32, sy: f32) -> Self {
        Affine {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            tx: 0.0,
            ty: 0.0,
        }
    }
    pub fn rotate(rad: f32) -> Self {
        let (s, co) = rad.sin_cos();
        Affine {
            a: co,
            b: -s,
            c: s,
            d: co,
            tx: 0.0,
            ty: 0.0,
        }
    }

    /// `self` composed with `rhs`: apply `rhs` first, then `self`.
    pub fn then(self, outer: Affine) -> Affine {
        outer.mul(self)
    }

    fn mul(self, rhs: Affine) -> Affine {
        Affine {
            a: self.a * rhs.a + self.b * rhs.c,
            b: self.a * rhs.b + self.b * rhs.d,
            c: self.c * rhs.a + self.d * rhs.c,
            d: self.c * rhs.b + self.d * rhs.d,
            tx: self.a * rhs.tx + self.b * rhs.ty + self.tx,
            ty: self.c * rhs.tx + self.d * rhs.ty + self.ty,
        }
    }

    /// The inverse transform, or `None` when the matrix is singular (a
    /// `scale(0)` collapses everything to a line or point - nothing maps
    /// back).
    pub fn invert(self) -> Option<Affine> {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-12 || !det.is_finite() {
            return None;
        }
        let inv = 1.0 / det;
        let (a, b, c, d) = (self.d * inv, -self.b * inv, -self.c * inv, self.a * inv);
        Some(Affine {
            a,
            b,
            c,
            d,
            tx: -(a * self.tx + b * self.ty),
            ty: -(c * self.tx + d * self.ty),
        })
    }

    /// The axis-aligned bounding box of `r` after this transform.
    pub fn transform_rect_bounds(self, r: Rect) -> Rect {
        let pts = [
            self.transform_point(Point::new(r.x, r.y)),
            self.transform_point(Point::new(r.right(), r.y)),
            self.transform_point(Point::new(r.x, r.bottom())),
            self.transform_point(Point::new(r.right(), r.bottom())),
        ];
        let (mut x0, mut y0, mut x1, mut y1) = (pts[0].x, pts[0].y, pts[0].x, pts[0].y);
        for p in &pts[1..] {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    pub fn transform_point(self, p: Point) -> Point {
        Point {
            x: self.a * p.x + self.b * p.y + self.tx,
            y: self.c * p.x + self.d * p.y + self.ty,
        }
    }

    pub fn is_identity(self) -> bool {
        self == Affine::IDENTITY
    }

    /// `true` when the matrix is a pure translation (optionally + integer flips
    /// are still axis-aligned; here we require exact scale 1).
    pub fn is_translation(self) -> bool {
        self.a == 1.0 && self.b == 0.0 && self.c == 0.0 && self.d == 1.0
    }

    pub fn determinant(self) -> f32 {
        self.a * self.d - self.b * self.c
    }

    pub fn inverse(self) -> Option<Affine> {
        let det = self.determinant();
        if det.abs() < f32::EPSILON {
            return None;
        }
        let inv = 1.0 / det;
        Some(Affine {
            a: self.d * inv,
            b: -self.b * inv,
            c: -self.c * inv,
            d: self.a * inv,
            tx: (self.b * self.ty - self.d * self.tx) * inv,
            ty: (self.c * self.tx - self.a * self.ty) * inv,
        })
    }
}

impl Mul for Affine {
    type Output = Affine;
    fn mul(self, rhs: Affine) -> Affine {
        Affine::mul(self, rhs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_geometry() {
        let r = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert_eq!(r.right(), 110.0);
        assert_eq!(r.bottom(), 70.0);
        assert!(r.contains(pt(10.0, 20.0)));
        assert!(!r.contains(pt(110.0, 20.0)));
        assert_eq!(r.center(), pt(60.0, 45.0));
    }

    #[test]
    fn rect_intersection_union() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(5.0, 5.0, 10.0, 10.0);
        assert_eq!(a.intersection(b), Some(Rect::new(5.0, 5.0, 5.0, 5.0)));
        assert_eq!(a.union(b), Rect::new(0.0, 0.0, 15.0, 15.0));
        assert_eq!(a.intersection(Rect::new(100.0, 100.0, 1.0, 1.0)), None);
    }

    #[test]
    fn rect_deflate() {
        let r = Rect::new(0.0, 0.0, 100.0, 100.0);
        let d = r.deflate(Edges::all(10.0));
        assert_eq!(d, Rect::new(10.0, 10.0, 80.0, 80.0));
    }

    #[test]
    fn affine_compose_and_invert() {
        let t = Affine::translate(10.0, 20.0);
        let s = Affine::scale(2.0, 3.0);
        // scale first, then translate
        let m = t.mul(s);
        assert_eq!(m.transform_point(pt(1.0, 1.0)), pt(12.0, 23.0));
        let inv = m.inverse().unwrap();
        let p = inv.transform_point(m.transform_point(pt(4.0, 5.0)));
        assert!((p.x - 4.0).abs() < 1e-4 && (p.y - 5.0).abs() < 1e-4);
    }

    #[test]
    fn affine_rotate_quarter_turn() {
        let m = Affine::rotate(std::f32::consts::FRAC_PI_2);
        let p = m.transform_point(pt(1.0, 0.0));
        assert!((p.x - 0.0).abs() < 1e-6 && (p.y - 1.0).abs() < 1e-6);
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn point_ops_and_helpers() {
        let a = pt(1.0, 2.0);
        let b = pt(3.0, 5.0);
        assert_eq!(a + b, pt(4.0, 7.0));
        assert_eq!(b - a, pt(2.0, 3.0));
        assert_eq!(a * 2.0, pt(2.0, 4.0));
        let mut m = a;
        m += b;
        assert_eq!(m, pt(4.0, 7.0));
        m -= b;
        assert_eq!(m, a);
        assert_eq!(Point::ZERO, pt(0.0, 0.0));
        assert_eq!(Point::new(2.0, 3.0).to_size(), size(2.0, 3.0));
        assert!(near(pt(0.0, 0.0).distance_to(pt(3.0, 4.0)), 5.0));
        assert_eq!(a.lerp(b, 0.0), a);
        assert_eq!(a.lerp(b, 1.0), b);
        assert_eq!(pt(1.4, 1.6).round(), pt(1.0, 2.0));
        assert!(pt(1.0, 2.0).is_finite());
        assert!(!pt(f32::NAN, 0.0).is_finite());
        assert!(!pt(0.0, f32::INFINITY).is_finite());
        assert_eq!(Point::default(), Point::ZERO);
    }

    #[test]
    fn size_ops() {
        let s = size(4.0, 3.0);
        assert_eq!(s.area(), 12.0);
        assert!(!s.is_empty());
        assert!(size(0.0, 5.0).is_empty());
        assert!(size(-1.0, 5.0).is_empty());
        assert!(s.is_finite());
        assert!(!size(f32::NAN, 1.0).is_finite());
        assert_eq!(size(-2.0, 3.0).non_negative(), size(0.0, 3.0));
        assert_eq!(size(f32::INFINITY, -1.0).non_negative(), Size::ZERO);
        assert_eq!(s.to_point(), pt(4.0, 3.0));
        assert_eq!(s.max(size(5.0, 1.0)), size(5.0, 3.0));
        assert_eq!(s.min(size(5.0, 1.0)), size(4.0, 1.0));
        assert_eq!(size(2.1, 2.9).ceil(), size(3.0, 3.0));
        assert_eq!(s * 2.0, size(8.0, 6.0));
        assert_eq!(s / 2.0, size(2.0, 1.5));
        assert_eq!(Size::ZERO, size(0.0, 0.0));
        assert_eq!(Size::default(), Size::ZERO);
    }

    #[test]
    fn rect_constructors_and_edges() {
        let r = Rect::from_origin_size(pt(1.0, 2.0), size(3.0, 4.0));
        assert_eq!(r, Rect::new(1.0, 2.0, 3.0, 4.0));
        assert_eq!(
            Rect::from_ltrb(1.0, 2.0, 4.0, 6.0),
            Rect::new(1.0, 2.0, 3.0, 4.0)
        );
        assert_eq!(r.origin(), pt(1.0, 2.0));
        assert_eq!(r.size(), size(3.0, 4.0));
        assert_eq!((r.left(), r.top()), (1.0, 2.0));
        assert!(!r.is_empty());
        assert!(Rect::new(0.0, 0.0, 0.0, 5.0).is_empty());
        assert_eq!(Rect::ZERO, Rect::new(0.0, 0.0, 0.0, 0.0));
        assert_eq!(Rect::default(), Rect::ZERO);
        assert_eq!(rect(1.0, 2.0, 3.0, 4.0), Rect::new(1.0, 2.0, 3.0, 4.0));
        assert_eq!(Size::new(3.0, 4.0), size(3.0, 4.0));
    }

    #[test]
    fn affine_invert_round_trips_and_rejects_singular() {
        let m = Affine::translate(-50.0, -20.0)
            .then(Affine::rotate(0.7))
            .then(Affine::scale(2.0, 0.5))
            .then(Affine::translate(50.0, 20.0));
        let inv = m.invert().expect("invertible");
        for p in [
            Point::new(0.0, 0.0),
            Point::new(13.0, -7.5),
            Point::new(120.0, 40.0),
        ] {
            let back = inv.transform_point(m.transform_point(p));
            assert!(
                (back.x - p.x).abs() < 1e-3 && (back.y - p.y).abs() < 1e-3,
                "{p:?} -> {back:?}"
            );
        }
        assert_eq!(Affine::scale(0.0, 1.0).invert(), None);
        assert_eq!(Affine::IDENTITY.invert(), Some(Affine::IDENTITY));
    }

    #[test]
    fn affine_rect_bounds_cover_the_rotated_corners() {
        // a 10x10 square rotated 45deg about its own centre
        let c = Point::new(5.0, 5.0);
        let m = Affine::translate(-c.x, -c.y)
            .then(Affine::rotate(std::f32::consts::FRAC_PI_4))
            .then(Affine::translate(c.x, c.y));
        let b = m.transform_rect_bounds(Rect::new(0.0, 0.0, 10.0, 10.0));
        let half = 50f32.sqrt();
        assert!(
            (b.x - (5.0 - half)).abs() < 1e-3 && (b.w - 2.0 * half).abs() < 1e-3,
            "{b:?}"
        );
    }

    #[test]
    fn rect_intersect_translate_inflate_round() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert!(a.intersects(Rect::new(5.0, 5.0, 1.0, 1.0)));
        assert!(!a.intersects(Rect::new(20.0, 0.0, 1.0, 1.0)));
        assert_eq!(a.translate(pt(2.0, 3.0)), Rect::new(2.0, 3.0, 10.0, 10.0));
        assert_eq!(
            a.inflate(Edges::all(1.0)),
            Rect::new(-1.0, -1.0, 12.0, 12.0)
        );
        assert_eq!(
            Rect::new(0.2, 0.7, 9.1, 9.1).round(),
            Rect::from_ltrb(0.0, 0.0, 10.0, 10.0)
        );
        assert_eq!(a.union(Rect::ZERO), a);
        assert_eq!(Rect::ZERO.union(a), a);
    }

    #[test]
    fn edges() {
        assert_eq!(Edges::ZERO, Edges::all(0.0));
        assert_eq!(
            Edges::xy(2.0, 3.0),
            Edges {
                top: 3.0,
                right: 2.0,
                bottom: 3.0,
                left: 2.0
            }
        );
        let e = Edges::all(5.0);
        assert_eq!(e.horizontal(), 10.0);
        assert_eq!(e.vertical(), 10.0);
        assert_eq!(e + Edges::all(1.0), Edges::all(6.0));
        assert_eq!(Edges::default(), Edges::ZERO);
    }

    #[test]
    fn affine_builders_and_predicates() {
        assert!(Affine::IDENTITY.is_identity());
        assert!(Affine::default().is_identity());
        assert!(Affine::translate(3.0, 4.0).is_translation());
        assert!(!Affine::scale(2.0, 2.0).is_translation());
        assert_eq!(Affine::scale(2.0, 3.0).determinant(), 6.0);
        assert_eq!(
            Affine::scale(2.0, 3.0).transform_point(pt(1.0, 1.0)),
            pt(2.0, 3.0)
        );
        let m = Affine::translate(1.0, 0.0).then(Affine::scale(10.0, 1.0));
        assert_eq!(m.transform_point(pt(0.0, 0.0)), pt(10.0, 0.0));
        let p =
            (Affine::translate(5.0, 0.0) * Affine::scale(2.0, 1.0)).transform_point(pt(1.0, 0.0));
        assert_eq!(p, pt(7.0, 0.0));
    }

    #[test]
    fn affine_inverse_singular() {
        assert!(Affine::scale(0.0, 1.0).inverse().is_none());
        let m = Affine {
            a: 1.0,
            b: 2.0,
            c: 2.0,
            d: 4.0,
            tx: 0.0,
            ty: 0.0,
        };
        assert!(m.inverse().is_none());
    }
}
