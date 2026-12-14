//! Shared CSS border geometry. See docs/adrs/ADR-0297.md.
//!
//! Styled borders are filled paths, never a solid ring with background-colour
//! gaps. Coordinates remain in DIPs; native canvases apply the surface DPI.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use rwg_geom::{Point, Rect};
use rwg_value::Color;

use crate::{BorderSpec, Canvas, Corners, FillRule, PathBuilder};

#[cfg(test)]
mod tests;

/// A CSS border side's paint style, independent of the CSS crate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BorderStyle {
    None,
    Hidden,
    #[default]
    Solid,
    Dashed,
    Dotted,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
}

#[derive(Clone, Copy)]
struct Sample {
    outer: Point,
    inner: Point,
    distance: f32,
}

fn mix(a: Point, b: Point, t: f32) -> Point {
    Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

fn distance(a: Point, b: Point) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

fn add(samples: &mut Vec<Sample>, outer: Point, inner: Point) {
    let centre = mix(outer, inner, 0.5);
    let length = samples.last().map_or(0.0, |p| {
        p.distance + distance(mix(p.outer, p.inner, 0.5), centre)
    });
    samples.push(Sample {
        outer,
        inner,
        distance: length,
    });
}

/// The outer and inner ellipse at a corner, with clockwise screen angles.
#[derive(Clone, Copy)]
struct Corner {
    outer: Point,
    inner: Point,
    radius: f32,
    rx: f32,
    ry: f32,
}

impl Corner {
    fn points(self, angle: f32) -> (Point, Point) {
        let (sin, cos) = angle.sin_cos();
        (
            Point::new(
                self.outer.x + self.radius * cos,
                self.outer.y + self.radius * sin,
            ),
            Point::new(self.inner.x + self.rx * cos, self.inner.y + self.ry * sin),
        )
    }

    fn arc(self, samples: &mut Vec<Sample>, start: f32, end: f32) {
        // At most 0.01 DIP chord error, including large radii. Keep the
        // allocation bounded for hostile dimensions; no per-DPI snapping.
        let step = (0.08 / self.radius.max(0.01)).sqrt().min(0.2);
        let count = (((end - start).abs() / step).ceil() as usize).clamp(1, 4096);
        for n in 0..=count {
            let a = start + (end - start) * n as f32 / count as f32;
            let (outer, inner) = self.points(a);
            add(samples, outer, inner);
        }
    }
}

fn at(samples: &[Sample], d: f32, depth: f32) -> Point {
    let next = samples.partition_point(|p| p.distance <= d);
    if next == 0 {
        return mix(samples[0].outer, samples[0].inner, depth);
    }
    if next == samples.len() {
        let p = samples[samples.len() - 1];
        return mix(p.outer, p.inner, depth);
    }
    let a = samples[next - 1];
    let b = samples[next];
    let t = (d - a.distance) / (b.distance - a.distance);
    mix(
        mix(a.outer, a.inner, depth),
        mix(b.outer, b.inner, depth),
        t,
    )
}

fn band(path: &mut PathBuilder, samples: &[Sample], from: f32, to: f32, lo: f32, hi: f32) {
    let start = samples.partition_point(|p| p.distance <= from);
    let end = samples.partition_point(|p| p.distance < to).max(start);
    let middle = &samples[start..end];
    path.move_to(at(samples, from, lo));
    for p in middle {
        path.line_to(mix(p.outer, p.inner, lo));
    }
    path.line_to(at(samples, to, lo));
    path.line_to(at(samples, to, hi));
    for p in middle.iter().rev() {
        path.line_to(mix(p.outer, p.inner, hi));
    }
    path.line_to(at(samples, from, hi));
    path.close();
}

fn segment_distance_squared(p: Point, a: Point, b: Point) -> f32 {
    let (x, y) = (b.x - a.x, b.y - a.y);
    let denominator = x * x + y * y;
    let t = if denominator > 0.0 {
        (((p.x - a.x) * x + (p.y - a.y) * y) / denominator).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let nearest = mix(a, b, t);
    (p.x - nearest.x).powi(2) + (p.y - nearest.y).powi(2)
}

struct DotEdges {
    first: usize,
    last: usize,
    bounds: Rect,
}

fn dot_edges(samples: &[Sample]) -> Vec<DotEdges> {
    (0..samples.len() - 1)
        .step_by(16)
        .map(|first| {
            let last = (first + 16).min(samples.len() - 1);
            let mut lo = samples[first].outer;
            let mut hi = lo;
            for p in &samples[first..=last] {
                for p in [p.outer, p.inner] {
                    lo.x = lo.x.min(p.x);
                    lo.y = lo.y.min(p.y);
                    hi.x = hi.x.max(p.x);
                    hi.y = hi.y.max(p.y);
                }
            }
            DotEdges {
                first,
                last,
                bounds: Rect::new(lo.x, lo.y, hi.x - lo.x, hi.y - lo.y),
            }
        })
        .collect()
}

fn dot(
    path: &mut PathBuilder,
    samples: &[Sample],
    edges: &[DotEdges],
    d: f32,
    max_radius: f32,
    closed: bool,
) {
    let centre = at(samples, d, 0.5);
    let mut radius2 = max_radius * max_radius;
    for group in edges {
        // Reject whole distant pieces of the contour. Bounds include both
        // band edges, so even collapsed/tight bands retain exact constraints.
        let dx = (group.bounds.x - centre.x)
            .max(centre.x - group.bounds.right())
            .max(0.0);
        let dy = (group.bounds.y - centre.y)
            .max(centre.y - group.bounds.bottom())
            .max(0.0);
        if dx * dx + dy * dy >= radius2 {
            continue;
        }
        for pair in samples[group.first..=group.last].windows(2) {
            radius2 = radius2
                .min(segment_distance_squared(
                    centre,
                    pair[0].outer,
                    pair[1].outer,
                ))
                .min(segment_distance_squared(
                    centre,
                    pair[0].inner,
                    pair[1].inner,
                ));
        }
    }
    if !closed {
        for p in [samples[0], *samples.last().unwrap()] {
            radius2 = radius2.min(segment_distance_squared(centre, p.outer, p.inner));
        }
    }
    let radius = radius2.sqrt();
    if radius > 0.0 {
        path.move_to(Point::new(centre.x + radius, centre.y));
        path.arc(centre, radius, 0.0, TAU);
        path.close();
    }
}

fn shade(c: Color, light: bool) -> Color {
    // Preserve alpha, including fully transparent borders. Mixing toward
    // white/black also gives black and white a visible relief.
    let channel = |v: u8| if light { v + (255 - v) / 3 } else { v / 2 };
    Color::rgba(channel(c.r), channel(c.g), channel(c.b), c.a)
}

fn path_for(paths: &mut Vec<(Color, PathBuilder)>, color: Color) -> &mut PathBuilder {
    let index = paths
        .iter()
        .position(|(c, _)| *c == color)
        .unwrap_or_else(|| {
            paths.push((color, PathBuilder::new()));
            paths.len() - 1
        });
    &mut paths[index].1
}

/// Paint a border's shared geometry. Returns false for borders whose visible
/// sides are all solid, retaining native solid fast paths.
pub fn paint_styled_border(
    canvas: &mut dyn Canvas,
    outer: Rect,
    c: Corners,
    b: &BorderSpec,
) -> bool {
    if b.styles == [BorderStyle::Solid; 4] {
        return false;
    }
    if ![outer.x, outer.y, outer.w, outer.h]
        .iter()
        .all(|v| v.is_finite())
        || outer.w <= 0.0
        || outer.h <= 0.0
    {
        return true;
    }
    let raw = [b.widths.top, b.widths.right, b.widths.bottom, b.widths.left];
    if b.styles
        .iter()
        .zip(raw)
        .all(|(style, width)| *style == BorderStyle::Solid || width <= 0.0)
    {
        return false;
    }
    let widths: [f32; 4] = std::array::from_fn(|i| {
        if matches!(b.styles[i], BorderStyle::None | BorderStyle::Hidden) || !raw[i].is_finite() {
            0.0
        } else {
            raw[i].max(0.0)
        }
    });
    let [t, r, bt, l] = widths;
    let collapse = |a: f32, b: f32, size: f32| {
        if a + b > size {
            size * (a / (a + b))
        } else {
            a
        }
    };
    let il = outer.x + collapse(l, r, outer.w);
    let ir = outer.right() - collapse(r, l, outer.w);
    let it = outer.y + collapse(t, bt, outer.h);
    let ib = outer.bottom() - collapse(bt, t, outer.h);
    let radii = [c.tl, c.tr, c.br, c.bl].map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
    let mut scale = 1.0_f32;
    for (sum, size) in [
        (radii[0] + radii[1], outer.w),
        (radii[2] + radii[3], outer.w),
        (radii[0] + radii[3], outer.h),
        (radii[1] + radii[2], outer.h),
    ] {
        if sum > size {
            scale = scale.min(size / sum);
        }
    }
    let radii = radii.map(|v| v * scale);
    let corners: [Corner; 4] = std::array::from_fn(|i| {
        let radius = radii[i];
        let left = i == 0 || i == 3;
        let top = i < 2;
        let rx = (radius - if left { l } else { r })
            .max(0.0)
            .min((ir - il).max(0.0) / 2.0);
        let ry = (radius - if top { t } else { bt })
            .max(0.0)
            .min((ib - it).max(0.0) / 2.0);
        Corner {
            outer: Point::new(
                if left {
                    outer.x + radius
                } else {
                    outer.right() - radius
                },
                if top {
                    outer.y + radius
                } else {
                    outer.bottom() - radius
                },
            ),
            inner: Point::new(
                if left { il + rx } else { ir - rx },
                if top { it + ry } else { ib - ry },
            ),
            radius,
            rx,
            ry,
        }
    });
    let colours = [b.color_top, b.color_right, b.color_bottom, b.color_left];
    let mut sides: [Vec<Sample>; 4] = std::array::from_fn(|side| {
        let width = widths[side];
        if width <= 0.0 {
            return Vec::new();
        }
        let prev = (side + 3) % 4;
        let next = (side + 1) % 4;
        // Each adjoining side owns a continuous share of the corner. A
        // zero-width side gives the whole corner to its visible neighbour.
        let base = PI + side as f32 * FRAC_PI_2;
        let split0 = base + FRAC_PI_2 * widths[prev] / (widths[prev] + width);
        let split1 = base + FRAC_PI_2 + FRAC_PI_2 * width / (width + widths[next]);
        let mut samples = Vec::new();
        corners[side].arc(&mut samples, split0, base + FRAC_PI_2);
        // Align both ends of the straight run on its tangent. For square
        // corners the outer edge is longer than the inner edge: spreading
        // that difference over the entire run would skew every dash cap.
        let first = *samples.last().unwrap();
        let (last_outer, last_inner) = corners[next].points(base + FRAC_PI_2);
        let tangent = [
            Point::new(1.0, 0.0),
            Point::new(0.0, 1.0),
            Point::new(-1.0, 0.0),
            Point::new(0.0, -1.0),
        ][side];
        let project = |p: Point| p.x * tangent.x + p.y * tangent.y;
        let from = project(first.outer).max(project(first.inner));
        let to = project(last_outer).min(project(last_inner));
        let shift = |p: Point, d: f32| {
            let delta = d - project(p);
            Point::new(p.x + delta * tangent.x, p.y + delta * tangent.y)
        };
        if from <= to {
            add(
                &mut samples,
                shift(first.outer, from),
                shift(first.inner, from),
            );
            add(&mut samples, shift(last_outer, to), shift(last_inner, to));
        }
        corners[next].arc(&mut samples, base + FRAC_PI_2, split1);
        samples
    });
    let mut paths = Vec::new();
    let mut visited = [false; 4];
    for first in 0..4 {
        let width = widths[first];
        let color = colours[first];
        let style = b.styles[first];
        if visited[first] || width <= 0.0 || color.a == 0 {
            continue;
        }
        let patterned = matches!(style, BorderStyle::Dashed | BorderStyle::Dotted);
        let matches = |i: usize| {
            patterned && b.styles[i] == style && widths[i] == width && colours[i] == color
        };
        let closed = (0..4).all(matches);
        // Begin at a real style boundary, including chains crossing left/top.
        if !closed && matches((first + 3) % 4) {
            continue;
        }
        let mut samples = std::mem::take(&mut sides[first]);
        let mut sharp = Vec::new();
        if closed && corners[first].radius == 0.0 {
            sharp.push(0.0);
        }
        let mut side = first;
        visited[first] = true;
        loop {
            let next = (side + 1) % 4;
            if next == first || !matches(next) {
                break;
            }
            side = next;
            visited[side] = true;
            if corners[side].radius == 0.0 {
                sharp.push(samples.last().map_or(0.0, |p: &Sample| p.distance));
            }
            for p in &sides[side] {
                add(&mut samples, p.outer, p.inner);
            }
        }
        let Some(last) = samples.last() else { continue };
        let length = last.distance;
        if length <= f32::EPSILON {
            continue;
        }
        let path = path_for(&mut paths, color);
        // Relief shading is relative to the original side, not chain order.
        let side = first;
        match style {
            BorderStyle::None | BorderStyle::Hidden => continue,
            BorderStyle::Dashed => {
                let n = (length / (6.0 * width)).ceil().clamp(1.0, 16384.0) as usize;
                let dash = length
                    / if closed {
                        (2 * n) as f32
                    } else {
                        (2 * n - 1) as f32
                    };
                for i in 0..n {
                    let from = 2.0 * i as f32 * dash - if closed { dash / 2.0 } else { 0.0 };
                    let to = from + dash;
                    if from < 0.0 {
                        band(path, &samples, length + from, length, 0.0, 1.0);
                    }
                    band(path, &samples, from.max(0.0), to.min(length), 0.0, 1.0);
                }
            }
            BorderStyle::Dotted => {
                let edges = dot_edges(&samples);
                // Sharp joins keep one full corner dot. Other joins do not
                // reset the phase. Closed runs emit each endpoint only once.
                let inset = (width / 2.0).min(length / 2.0);
                if closed {
                    if sharp.is_empty() {
                        sharp.push(0.0);
                    }
                    sharp.push(sharp[0] + length);
                } else {
                    sharp.retain(|d| *d > inset && *d < length - inset);
                    sharp.insert(0, inset);
                    sharp.push((length - inset).max(inset));
                }
                for span in sharp.windows(2) {
                    let n = ((span[1] - span[0]) / (2.0 * width))
                        .round()
                        .clamp(1.0, 16384.0) as usize;
                    for i in 0..n {
                        let d = span[0] + (span[1] - span[0]) * i as f32 / n as f32;
                        dot(path, &samples, &edges, d % length, width / 2.0, closed);
                    }
                }
                if !closed {
                    dot(
                        path,
                        &samples,
                        &edges,
                        *sharp.last().unwrap(),
                        width / 2.0,
                        false,
                    );
                }
            }
            BorderStyle::Double => {
                band(path, &samples, 0.0, length, 0.0, 1.0 / 3.0);
                band(path, &samples, 0.0, length, 2.0 / 3.0, 1.0);
            }
            BorderStyle::Groove | BorderStyle::Ridge | BorderStyle::Inset | BorderStyle::Outset => {
                let light = (side == 1 || side == 2)
                    ^ matches!(style, BorderStyle::Ridge | BorderStyle::Outset);
                let halves = matches!(style, BorderStyle::Groove | BorderStyle::Ridge);
                let path = path_for(&mut paths, shade(color, light));
                band(
                    path,
                    &samples,
                    0.0,
                    length,
                    0.0,
                    if halves { 0.5 } else { 1.0 },
                );
                if halves {
                    band(
                        path_for(&mut paths, shade(color, !light)),
                        &samples,
                        0.0,
                        length,
                        0.5,
                        1.0,
                    );
                }
                continue;
            }
            BorderStyle::Solid => band(path, &samples, 0.0, length, 0.0, 1.0),
        }
    }
    // One fill per colour joins matching sides without antialiased seams
    // or double blending of a translucent corner.
    for (color, mut path) in paths {
        let path = path.build();
        if !path.is_empty() {
            canvas.fill_path(&path, FillRule::NonZero, color);
        }
    }
    true
}
