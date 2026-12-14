//! `transform` as typed functions (ADR-0095): parsed once here for paint,
//! hit-testing and transitions alike, composed into an [`Affine`], and
//! interpolated the way CSS Transforms 1 says.
//!
//! 2D only, lengths in px (as paint has always resolved them):
//! `translate[X|Y]()`, `scale[X|Y]()`, `rotate()`, `skew[X|Y]()`,
//! `matrix()`.

use rwg_geom::Affine;
use rwg_value::names::ident;

use crate::tokenizer::{Token, tokenize};

/// One transform function. Angles in radians, lengths in px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TransformFn {
    /// `translate()`, `translateX()`, `translateY()`
    Translate(f32, f32),
    /// `scale()`, `scaleX()`, `scaleY()`
    Scale(f32, f32),
    Rotate(f32),
    /// `skew()`, `skewX()`, `skewY()`
    Skew(f32, f32),
    /// `matrix(a, b, c, d, e, f)`, CSS's order: x' = a*x + c*y + e,
    /// y' = b*x + d*y + f
    Matrix([f32; 6]),
}

impl TransformFn {
    /// The function as a matrix.
    pub fn affine(self) -> Affine {
        match self {
            TransformFn::Translate(x, y) => Affine::translate(x, y),
            TransformFn::Scale(x, y) => Affine::scale(x, y),
            TransformFn::Rotate(a) => Affine::rotate(a),
            TransformFn::Skew(ax, ay) => from_css([1.0, ay.tan(), ax.tan(), 1.0, 0.0, 0.0]),
            TransformFn::Matrix(m) => from_css(m),
        }
    }

    /// The identity of the same kind - what `none` stands for against it.
    fn identity(self) -> TransformFn {
        match self {
            TransformFn::Translate(..) => TransformFn::Translate(0.0, 0.0),
            TransformFn::Scale(..) => TransformFn::Scale(1.0, 1.0),
            TransformFn::Rotate(_) => TransformFn::Rotate(0.0),
            TransformFn::Skew(..) => TransformFn::Skew(0.0, 0.0),
            TransformFn::Matrix(_) => TransformFn::Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        }
    }

    fn same_kind(self, o: TransformFn) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&o)
    }

    fn to_css(self) -> String {
        match self {
            TransformFn::Translate(x, y) => format!("translate({x}px, {y}px)"),
            TransformFn::Scale(x, y) => format!("scale({x}, {y})"),
            TransformFn::Rotate(a) => format!("rotate({}deg)", a.to_degrees()),
            TransformFn::Skew(x, y) => {
                format!("skew({}deg, {}deg)", x.to_degrees(), y.to_degrees())
            }
            TransformFn::Matrix([a, b, c, d, e, f]) => {
                format!("matrix({a}, {b}, {c}, {d}, {e}, {f})")
            }
        }
    }
}

/// CSS `matrix()` order -> [`Affine`] (row-major: x' = a*x + b*y + tx).
fn from_css([a, b, c, d, e, f]: [f32; 6]) -> Affine {
    Affine {
        a,
        b: c,
        c: b,
        d,
        tx: e,
        ty: f,
    }
}

/// [`Affine`] -> CSS `matrix()` order.
fn to_css_order(m: Affine) -> [f32; 6] {
    [m.a, m.c, m.b, m.d, m.tx, m.ty]
}

/// The list composed: functions apply to the coordinate system in list
/// order, so the **last** one transforms a point first.
pub fn to_affine(list: &[TransformFn]) -> Affine {
    list.iter()
        .rev()
        .fold(Affine::IDENTITY, |total, f| total.then(f.affine()))
}

/// The list as CSS text (`none` when empty) - what an animated style
/// stores.
pub fn to_css(list: &[TransformFn]) -> String {
    if list.is_empty() {
        return ident::NONE.to_string();
    }
    list.iter()
        .map(|f| f.to_css())
        .collect::<Vec<_>>()
        .join(" ")
}

// --- parsing ----------------------------------------------------------------

/// `none` -> an empty list; an invalid value (an unknown function, a
/// length paint can't resolve) -> `None`, as a whole.
pub fn parse(src: &str) -> Option<Vec<TransformFn>> {
    let toks: Vec<Token> = tokenize(src)
        .into_iter()
        .filter(|t| !matches!(t, Token::Whitespace | Token::Eof))
        .collect();
    if let [Token::Ident(n)] = toks.as_slice()
        && n.eq_ignore_ascii_case(ident::NONE)
    {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    let mut rest = toks.as_slice();
    while let Some(t) = rest.first() {
        let Token::Function(name) = t else {
            return None;
        };
        let (args, after) = args_of(&rest[1..])?;
        out.push(function(&name.to_ascii_lowercase(), &args)?);
        rest = after;
    }
    (!out.is_empty()).then_some(out)
}

/// The comma-separated arguments of a call whose name is already
/// consumed, and what follows its `)`.
fn args_of<'a, 'i>(toks: &'a [Token<'i>]) -> Option<(Vec<&'a [Token<'i>]>, &'a [Token<'i>])> {
    let mut args = Vec::new();
    let mut start = 0;
    for (i, t) in toks.iter().enumerate() {
        match t {
            Token::Comma => {
                args.push(&toks[start..i]);
                start = i + 1;
            }
            Token::RParen => {
                if i > start || !args.is_empty() {
                    args.push(&toks[start..i]);
                }
                return Some((args, &toks[i + 1..]));
            }
            Token::Function(_) | Token::LParen => return None,
            _ => {}
        }
    }
    None
}

fn number(a: &[Token]) -> Option<f32> {
    match a {
        [Token::Number { value, .. }] => Some(*value as f32),
        _ => None,
    }
}

/// A `<length>` in px (`0` may drop the unit).
fn px(a: &[Token]) -> Option<f32> {
    match a {
        [Token::Dimension { value, unit }] if unit.eq_ignore_ascii_case("px") => {
            Some(*value as f32)
        }
        [Token::Number { value, .. }] if *value == 0.0 => Some(0.0),
        _ => None,
    }
}

/// An `<angle>` in radians (`0` may drop the unit).
fn angle(a: &[Token]) -> Option<f32> {
    match a {
        [Token::Dimension { value, unit }] => {
            let v = *value as f32;
            Some(match unit.to_ascii_lowercase().as_str() {
                "deg" => v.to_radians(),
                "rad" => v,
                "grad" => v * std::f32::consts::PI / 200.0,
                "turn" => v * std::f32::consts::TAU,
                _ => return None,
            })
        }
        [Token::Number { value, .. }] if *value == 0.0 => Some(0.0),
        _ => None,
    }
}

fn function(name: &str, args: &[&[Token]]) -> Option<TransformFn> {
    Some(match (name, args) {
        ("translate", [x]) => TransformFn::Translate(px(x)?, 0.0),
        ("translate", [x, y]) => TransformFn::Translate(px(x)?, px(y)?),
        ("translatex", [x]) => TransformFn::Translate(px(x)?, 0.0),
        ("translatey", [y]) => TransformFn::Translate(0.0, px(y)?),
        ("scale", [s]) => {
            let s = number(s)?;
            TransformFn::Scale(s, s)
        }
        ("scale", [x, y]) => TransformFn::Scale(number(x)?, number(y)?),
        ("scalex", [x]) => TransformFn::Scale(number(x)?, 1.0),
        ("scaley", [y]) => TransformFn::Scale(1.0, number(y)?),
        ("rotate", [a]) => TransformFn::Rotate(angle(a)?),
        ("skew", [x]) => TransformFn::Skew(angle(x)?, 0.0),
        ("skew", [x, y]) => TransformFn::Skew(angle(x)?, angle(y)?),
        ("skewx", [x]) => TransformFn::Skew(angle(x)?, 0.0),
        ("skewy", [y]) => TransformFn::Skew(0.0, angle(y)?),
        ("matrix", [a, b, c, d, e, f]) => TransformFn::Matrix([
            number(a)?,
            number(b)?,
            number(c)?,
            number(d)?,
            number(e)?,
            number(f)?,
        ]),
        _ => return None,
    })
}

// --- interpolation ----------------------------------------------------------

/// `from` -> `to` at eased progress `p` (CSS Transforms 1):
/// - both lists empty: empty;
/// - one empty (`none`): it stands for the other list's identities;
/// - the same length with each pair of the same kind: function by function
///   (two matrices go through decomposition);
/// - otherwise: each list as one matrix, decomposed and interpolated.
pub fn interpolate(from: &[TransformFn], to: &[TransformFn], p: f32) -> Vec<TransformFn> {
    let ident = |l: &[TransformFn]| l.iter().map(|f| f.identity()).collect::<Vec<_>>();
    let (from, to) = match (from.is_empty(), to.is_empty()) {
        (true, true) => return Vec::new(),
        (true, false) => (ident(to), to.to_vec()),
        (false, true) => (from.to_vec(), ident(from)),
        _ => (from.to_vec(), to.to_vec()),
    };
    if from.len() == to.len() && from.iter().zip(&to).all(|(a, b)| a.same_kind(*b)) {
        return from
            .iter()
            .zip(&to)
            .map(|(a, b)| lerp_fn(*a, *b, p))
            .collect();
    }
    vec![TransformFn::Matrix(lerp_matrix(
        to_css_order(to_affine(&from)),
        to_css_order(to_affine(&to)),
        p,
    ))]
}

fn lerp(a: f32, b: f32, p: f32) -> f32 {
    a + (b - a) * p
}

fn lerp_fn(a: TransformFn, b: TransformFn, p: f32) -> TransformFn {
    use TransformFn::*;
    match (a, b) {
        (Translate(ax, ay), Translate(bx, by)) => Translate(lerp(ax, bx, p), lerp(ay, by, p)),
        (Scale(ax, ay), Scale(bx, by)) => Scale(lerp(ax, bx, p), lerp(ay, by, p)),
        (Rotate(a), Rotate(b)) => Rotate(lerp(a, b, p)),
        (Skew(ax, ay), Skew(bx, by)) => Skew(lerp(ax, bx, p), lerp(ay, by, p)),
        (Matrix(a), Matrix(b)) => Matrix(lerp_matrix(a, b, p)),
        _ => b,
    }
}

/// A 2D matrix split into translate, rotate, a residual 2x2 (skew) and
/// scale: M = T - R(angle) - K - S.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Decomposed {
    tx: f32,
    ty: f32,
    sx: f32,
    sy: f32,
    angle: f32,
    k: [f32; 4],
}

/// CSS Transforms 1's 2D decomposition, in column terms: the columns'
/// lengths are the scales (one negated for a flip), the first column's
/// direction the angle, and what's left after un-rotating the residual.
fn decompose([a, b, c, d, e, f]: [f32; 6]) -> Decomposed {
    let mut sx = a.hypot(b);
    let mut sy = c.hypot(d);
    if a * d - b * c < 0.0 {
        if a < d {
            sx = -sx;
        } else {
            sy = -sy;
        }
    }
    let (c0x, c0y) = if sx != 0.0 { (a / sx, b / sx) } else { (a, b) };
    let (c1x, c1y) = if sy != 0.0 { (c / sy, d / sy) } else { (c, d) };
    let angle = c0y.atan2(c0x);
    let (sn, cs) = angle.sin_cos();
    // K = R(-angle) - [c0 c1]
    let k = [
        cs * c0x + sn * c0y,
        -sn * c0x + cs * c0y,
        cs * c1x + sn * c1y,
        -sn * c1x + cs * c1y,
    ];
    Decomposed {
        tx: e,
        ty: f,
        sx,
        sy,
        angle,
        k,
    }
}

fn recompose(m: Decomposed) -> [f32; 6] {
    // K - S
    let [k11, k21, k12, k22] = m.k;
    let (ks11, ks21, ks12, ks22) = (k11 * m.sx, k21 * m.sx, k12 * m.sy, k22 * m.sy);
    // R(angle) - K - S
    let (sn, cs) = m.angle.sin_cos();
    [
        cs * ks11 - sn * ks21,
        sn * ks11 + cs * ks21,
        cs * ks12 - sn * ks22,
        sn * ks12 + cs * ks22,
        m.tx,
        m.ty,
    ]
}

fn lerp_matrix(a: [f32; 6], b: [f32; 6], p: f32) -> [f32; 6] {
    let mut da = decompose(a);
    let db = decompose(b);
    // a flip on opposite axes: express `a`'s as a rotation instead
    if (da.sx < 0.0 && db.sy < 0.0) || (da.sy < 0.0 && db.sx < 0.0) {
        da.sx = -da.sx;
        da.sy = -da.sy;
        da.angle += if da.angle < 0.0 {
            std::f32::consts::PI
        } else {
            -std::f32::consts::PI
        };
    }
    // the short way round
    let mut delta = db.angle - da.angle;
    if delta > std::f32::consts::PI {
        delta -= std::f32::consts::TAU;
    } else if delta < -std::f32::consts::PI {
        delta += std::f32::consts::TAU;
    }
    recompose(Decomposed {
        tx: lerp(da.tx, db.tx, p),
        ty: lerp(da.ty, db.ty, p),
        sx: lerp(da.sx, db.sx, p),
        sy: lerp(da.sy, db.sy, p),
        angle: da.angle + delta * p,
        k: [
            lerp(da.k[0], db.k[0], p),
            lerp(da.k[1], db.k[1], p),
            lerp(da.k[2], db.k[2], p),
            lerp(da.k[3], db.k[3], p),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_geom::Point;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    fn at(list: &[TransformFn], x: f32, y: f32) -> Point {
        to_affine(list).transform_point(Point::new(x, y))
    }

    #[test]
    fn parses_every_function_and_composes_in_css_order() {
        let l = parse("rotate(90deg) translateX(100px)").unwrap();
        let p = at(&l, 0.0, 0.0);
        assert!(close(p.x, 0.0) && close(p.y, 100.0), "{p:?}");
        let l = parse("translate(10px) scale(2)").unwrap();
        assert!(close(at(&l, 1.0, 0.0).x, 12.0));
        assert_eq!(parse("none").unwrap(), []);
        assert_eq!(
            parse("skewX(45deg)").unwrap(),
            [TransformFn::Skew(std::f32::consts::FRAC_PI_4, 0.0)]
        );
        let p = at(&parse("skewX(45deg)").unwrap(), 0.0, 10.0);
        assert!(
            close(p.x, 10.0) && close(p.y, 10.0),
            "skewX shifts x by y: {p:?}"
        );
        let p = at(&parse("matrix(1, 0, 0, 1, 5, 7)").unwrap(), 1.0, 1.0);
        assert!(close(p.x, 6.0) && close(p.y, 8.0));
        let p = at(&parse("matrix(0, 1, -1, 0, 0, 0)").unwrap(), 1.0, 0.0);
        assert!(close(p.x, 0.0) && close(p.y, 1.0), "a quarter turn: {p:?}");
        assert!(close(
            match parse("rotate(0.25turn)").unwrap()[0] {
                TransformFn::Rotate(a) => a,
                _ => 0.0,
            },
            std::f32::consts::FRAC_PI_2
        ));
        // all or nothing
        assert!(parse("translateX(10%)").is_none());
        assert!(parse("translateX(10px) wobble(1)").is_none());
        assert!(parse("").is_none());
        // round trip through the text an animated style stores
        let l = parse("translate(3px, 4px) rotate(30deg) skew(10deg, 0deg) scale(2, 3)").unwrap();
        let back = parse(&to_css(&l)).unwrap();
        for (a, b) in l.iter().zip(&back) {
            let (ma, mb) = (a.affine(), b.affine());
            assert!(close(ma.a, mb.a) && close(ma.b, mb.b) && close(ma.tx, mb.tx));
        }
    }

    #[test]
    fn matching_lists_interpolate_function_by_function() {
        let a = parse("translateX(0px) rotate(0deg)").unwrap();
        let b = parse("translateX(100px) rotate(90deg)").unwrap();
        let mid = interpolate(&a, &b, 0.5);
        assert_eq!(mid[0], TransformFn::Translate(50.0, 0.0));
        assert!(matches!(mid[1], TransformFn::Rotate(r) if close(r, std::f32::consts::FRAC_PI_4)));
        // none stands for the identities
        let mid = interpolate(&[], &parse("scale(3)").unwrap(), 0.5);
        assert_eq!(mid, [TransformFn::Scale(2.0, 2.0)]);
        let mid = interpolate(&parse("translateY(20px)").unwrap(), &[], 0.25);
        assert_eq!(mid, [TransformFn::Translate(0.0, 15.0)]);
        // a rotation past half a turn keeps going the declared way
        let mid = interpolate(
            &parse("rotate(0deg)").unwrap(),
            &parse("rotate(270deg)").unwrap(),
            0.5,
        );
        assert!(matches!(mid[0], TransformFn::Rotate(r) if close(r.to_degrees(), 135.0)));
    }

    #[test]
    fn mismatched_lists_go_through_the_matrix() {
        // scale then rotate vs rotate then scale: different shapes
        let a = parse("scale(1)").unwrap();
        let b = parse("rotate(90deg) scale(3)").unwrap();
        let mid = interpolate(&a, &b, 0.5);
        assert!(matches!(mid.as_slice(), [TransformFn::Matrix(_)]));
        let m = to_affine(&mid);
        // half-way: a 45 deg turn at scale 2
        let p = m.transform_point(Point::new(1.0, 0.0));
        let s = 2.0 * std::f32::consts::FRAC_1_SQRT_2;
        assert!(close(p.x, s) && close(p.y, s), "{p:?}");
        // the ends are exact
        let end = to_affine(&interpolate(&a, &b, 1.0)).transform_point(Point::new(1.0, 0.0));
        assert!(close(end.x, 0.0) && close(end.y, 3.0), "{end:?}");
    }

    #[test]
    fn decomposition_round_trips() {
        for src in [
            "matrix(1, 0, 0, 1, 0, 0)",
            "rotate(30deg) scale(2, 3) translate(5px, 6px)",
            "skewX(20deg) rotate(-120deg)",
            "scale(-1, 1)",
            "matrix(2, 1, 0.5, 3, 10, -4)",
        ] {
            let m = to_css_order(to_affine(&parse(src).unwrap()));
            let r = recompose(decompose(m));
            for (x, y) in m.iter().zip(&r) {
                assert!(close(*x, *y), "{src}: {m:?} vs {r:?}");
            }
        }
    }

    /// Angles in every unit and a bare `0`; a length in another unit, an
    /// unknown angle unit, a nested function or a parenthesis aren't
    /// transforms.
    #[test]
    fn angle_units_and_what_isnt_a_transform() {
        let rot = |src: &str| match parse(src).unwrap()[..] {
            [TransformFn::Rotate(a)] => a,
            _ => panic!("{src}"),
        };
        let quarter = std::f32::consts::FRAC_PI_2;
        assert!(close(rot("rotate(100grad)"), quarter));
        assert!(close(rot("rotate(1.5707964rad)"), quarter));
        assert!(close(rot("rotate(0)"), 0.0));
        assert_eq!(
            parse("translate(0, 0)").unwrap(),
            [TransformFn::Translate(0.0, 0.0)]
        );
        for bad in [
            "rotate(10furlong)",
            "rotate(5)",
            "translate(2em)",
            "scale(1px)",
            "rotate(calc(1deg))",
            "rotate((1deg))",
            "rotate(10deg",
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }

    /// `none` against a skew or a matrix stands for its identity; two
    /// matrices with flips on opposite axes interpolate through a
    /// rotation, the short way round.
    #[test]
    fn none_against_skew_and_matrix_and_opposite_flips() {
        let skew = parse("skew(20deg, 10deg)").unwrap();
        let half = interpolate(&[], &skew, 0.5);
        let TransformFn::Skew(x, y) = half[0] else {
            panic!("{half:?}")
        };
        assert!(close(x, 10f32.to_radians()) && close(y, 5f32.to_radians()));
        let m = parse("matrix(2, 0, 0, 2, 10, 0)").unwrap();
        let half = interpolate(&m, &[], 0.5);
        let p = at(&half, 1.0, 0.0);
        assert!(close(p.x, 6.5) && close(p.y, 0.0), "{p:?}");
        // a flip in x against a flip in y: both are a half turn
        let fx = parse("matrix(-1, 0, 0, 1, 0, 0)").unwrap();
        let fy = parse("matrix(1, 0, 0, -1, 0, 0)").unwrap();
        for p in [0.0, 0.5, 1.0] {
            let m = interpolate(&fx, &fy, p);
            let q = at(&m, 1.0, 1.0);
            assert!(q.x.is_finite() && q.y.is_finite(), "{p}: {q:?}");
        }
        let end = at(&interpolate(&fx, &fy, 1.0), 1.0, 1.0);
        assert!(close(end.x, 1.0) && close(end.y, -1.0), "{end:?}");
        // the short way: 170deg to -170deg passes 180, not 0
        let a = parse("matrix(-0.98480775, 0.17364818, -0.17364818, -0.98480775, 0, 0)").unwrap();
        let b = parse("matrix(-0.98480775, -0.17364818, 0.17364818, -0.98480775, 0, 0)").unwrap();
        let mid = at(&interpolate(&a, &b, 0.5), 1.0, 0.0);
        assert!(close(mid.x, -1.0) && close(mid.y, 0.0), "{mid:?}");
    }
}
