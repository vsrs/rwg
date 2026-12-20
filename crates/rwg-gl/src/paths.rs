//! Cache object-space triangles across frames. A degenerate fourth vertex
//! lets path triangles share the instanced quad stream and clip stack.
use super::Instance;
use ly::math::{Point, point};
use lyon_tessellation as ly;
use rwg_gfx::{FillRule, LineCap, LineJoin, Path, PathEl, Stroke};
use rwg_value::Color;
use std::collections::VecDeque;

struct Mesh {
    path: Path,
    rule: FillRule,
    stroke: Option<Stroke>,
    triangles: Vec<[f32; 6]>,
}
#[derive(Default)]
pub(super) struct Meshes {
    cache: VecDeque<Mesh>,
    count: usize,
}
impl Meshes {
    pub fn emit(
        &mut self,
        out: &mut Vec<Instance>,
        path: &Path,
        rule: FillRule,
        stroke: Option<Stroke>,
        color: Color,
        fault: &mut Option<String>,
    ) {
        if path.is_empty() {
            return;
        }
        if !self
            .cache
            .iter()
            .any(|m| m.path == *path && m.rule == rule && m.stroke == stroke)
        {
            let triangles = match tessellate(path, rule, stroke) {
                Ok(t) => t,
                Err(e) => {
                    *fault = Some(e);
                    return;
                }
            };
            if triangles.len() > 65536 {
                *fault = Some("path mesh exceeds budget".into());
                return;
            }
            while self.cache.len() >= 128 || self.count + triangles.len() > 65536 {
                self.count -= self.cache.pop_front().unwrap().triangles.len();
            }
            self.count += triangles.len();
            self.cache.push_back(Mesh {
                path: path.clone(),
                rule,
                stroke,
                triangles,
            });
        }
        let mesh = self
            .cache
            .iter()
            .find(|m| m.path == *path && m.rule == rule && m.stroke == stroke)
            .unwrap();
        for &[x, y, u, v, s, t] in &mesh.triangles {
            out.push(Instance {
                rect: [x, y, u, v],
                data: [s, t, 0., 0.],
                kind: 7.,
                color: [color.r, color.g, color.b, color.a],
                ..Default::default()
            });
        }
    }
}
fn tessellate(
    path: &Path,
    rule: FillRule,
    stroke: Option<Stroke>,
) -> Result<Vec<[f32; 6]>, String> {
    let mut b = ly::path::Path::builder();
    let mut open = false;
    let mut last = point(0., 0.);
    let at = |p: rwg_geom::Point| point(p.x, p.y);
    for &el in path.elements() {
        if !open && !matches!(el, PathEl::MoveTo(_) | PathEl::Close) {
            b.begin(last);
            open = true
        }
        match el {
            PathEl::MoveTo(p) => {
                if open {
                    b.end(false)
                }
                last = at(p);
                b.begin(last);
                open = true;
            }
            PathEl::LineTo(p) => {
                b.line_to(at(p));
            }
            PathEl::QuadTo(c, p) => {
                b.quadratic_bezier_to(at(c), at(p));
            }
            PathEl::CubicTo(c, d, p) => {
                b.cubic_bezier_to(at(c), at(d), at(p));
            }
            PathEl::Close => {
                if open {
                    b.end(true);
                    open = false;
                }
            }
        }
    }
    if open {
        b.end(false)
    }
    let mut buf = ly::VertexBuffers::<Point, u32>::new();
    let p = b.build();
    if let Some(s) = stroke {
        let cap = match s.cap {
            LineCap::Butt => ly::LineCap::Butt,
            LineCap::Round => ly::LineCap::Round,
            LineCap::Square => ly::LineCap::Square,
        };
        let join = match s.join {
            LineJoin::Miter => ly::LineJoin::Miter,
            LineJoin::Round => ly::LineJoin::Round,
            LineJoin::Bevel => ly::LineJoin::Bevel,
        };
        let opt = ly::StrokeOptions::default()
            .with_line_width(s.width)
            .with_line_join(join)
            .with_line_cap(cap)
            .with_miter_limit(s.miter_limit.max(1.));
        ly::StrokeTessellator::new().tessellate_path(
            &p,
            &opt,
            &mut ly::BuffersBuilder::new(&mut buf, |v: ly::StrokeVertex| v.position()),
        )
    } else {
        let opt = ly::FillOptions::default().with_fill_rule(if rule == FillRule::NonZero {
            ly::FillRule::NonZero
        } else {
            ly::FillRule::EvenOdd
        });
        ly::FillTessellator::new().tessellate_path(
            &p,
            &opt,
            &mut ly::BuffersBuilder::new(&mut buf, |v: ly::FillVertex| v.position()),
        )
    }
    .map_err(|e| format!("path tessellation: {e:?}"))?;
    Ok(buf
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|tri| {
            let [a, b, c] = tri.map(|i| buf.vertices[i as usize]);
            [a.x, a.y, b.x, b.y, c.x, c.y]
        })
        .collect())
}
