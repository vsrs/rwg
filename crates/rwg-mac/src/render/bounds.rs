//! Where each opacity group of a display list draws (ADR-0250): a
//! transparency layer bounded to it costs its own area, not the whole
//! clip's - a CoreGraphics layer is made, cleared and blended back by the
//! CPU, every frame for an animation.

use rwg_geom::{Affine, Edges, Rect};
use rwg_gfx::DrawCmd;

/// Room around a glyph run's pen box, in ems: accents, descenders and
/// swashes reach past it.
const GLYPH_MARGIN_EM: f32 = 1.0;

/// An opacity group as the renderer draws it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Layer {
    /// the rect it draws in, in the space current at the push - `None`
    /// when something in it has no known extent (unbounded then). A
    /// superset: a layer clips to it
    pub(crate) bounds: Option<Rect>,
    /// it draws one thing, nothing nested: that thing drawn with the
    /// group's alpha is the same picture, with no layer
    pub(crate) single: bool,
}

/// For each `PushOpacity` of `cmds`, in order, what its group draws.
pub(crate) fn opacity_layers<'a>(cmds: impl IntoIterator<Item = &'a DrawCmd>) -> Vec<Layer> {
    let mut out: Vec<Layer> = Vec::new();
    let mut groups: Vec<Group> = Vec::new();
    // current space -> root, and the clips, in root space
    let mut space: Vec<Affine> = vec![Affine::IDENTITY];
    let mut clips: Vec<Option<Rect>> = vec![None];
    let cur = |space: &Vec<Affine>| *space.last().unwrap_or(&Affine::IDENTITY);
    for cmd in cmds {
        let local = match cmd {
            DrawCmd::PushTransform(m) => {
                space.push(m.then(cur(&space)));
                if let Some(g) = groups.last_mut() {
                    g.ops += 2;
                }
                continue;
            }
            DrawCmd::PopTransform => {
                if space.len() > 1 {
                    space.pop();
                }
                continue;
            }
            DrawCmd::PushClip { rect, .. } => {
                let r = cur(&space).transform_rect_bounds(*rect);
                let c = match clips.last().copied().flatten() {
                    Some(prev) => prev
                        .intersection(r)
                        .unwrap_or(Rect::new(r.x, r.y, 0.0, 0.0)),
                    None => r,
                };
                clips.push(Some(c));
                if let Some(g) = groups.last_mut() {
                    g.ops += 2;
                }
                continue;
            }
            DrawCmd::PopClip => {
                if clips.len() > 1 {
                    clips.pop();
                }
                continue;
            }
            DrawCmd::PushOpacity(_) => {
                if let Some(g) = groups.last_mut() {
                    g.ops += 2;
                }
                let at = out.len();
                out.push(Layer {
                    bounds: None,
                    single: false,
                });
                groups.push(Group {
                    at,
                    to_group: cur(&space).invert(),
                    ink: None,
                    empty: true,
                    ops: 0,
                });
                continue;
            }
            DrawCmd::PopOpacity => {
                let Some(g) = groups.pop() else { continue };
                // what the group drew counts for the one around it
                if let Some(outer) = groups.last_mut()
                    && !g.empty
                {
                    outer.add(g.ink);
                }
                out[g.at] = Layer {
                    bounds: if g.empty {
                        Some(Rect::new(0.0, 0.0, 0.0, 0.0))
                    } else {
                        g.ink
                            .zip(g.to_group)
                            .map(|(r, m)| m.transform_rect_bounds(r))
                    },
                    single: g.ops <= 1,
                };
                continue;
            }
            other => extent(other),
        };
        // in root space, inside the clips
        let ink = local.map(|r| {
            let r = cur(&space).transform_rect_bounds(r);
            match clips.last().copied().flatten() {
                Some(c) => r.intersection(c).unwrap_or(Rect::new(r.x, r.y, 0.0, 0.0)),
                None => r,
            }
        });
        if let Some(g) = groups.last_mut() {
            g.add(ink);
            g.ops += 1;
        }
    }
    out
}

/// An opacity group being walked.
struct Group {
    /// its index in the result
    at: usize,
    /// root space -> the group's space
    to_group: Option<Affine>,
    /// what it draws, in root space; `None` when unknown
    ink: Option<Rect>,
    /// nothing drawn yet
    empty: bool,
    /// drawing commands in it, a nested push counting as two
    ops: u32,
}

impl Group {
    /// Add `ink` (in root space; `None`: unknown extent) to what it draws.
    fn add(&mut self, ink: Option<Rect>) {
        self.ink = if self.empty {
            ink
        } else {
            self.ink.zip(ink).map(|(a, b)| a.union(b))
        };
        self.empty = false;
    }
}

/// The rect one drawing command paints in, in its own space; `None` when
/// unknown.
fn extent(cmd: &DrawCmd) -> Option<Rect> {
    Some(match cmd {
        DrawCmd::FillRect { rect, .. }
        | DrawCmd::FillRoundRect { rect, .. }
        | DrawCmd::Gradient { rect, .. }
        | DrawCmd::BackgroundRect { rect, .. }
        | DrawCmd::BackgroundRoundRect { rect, .. }
        | DrawCmd::BackgroundGradient { rect, .. } => *rect,
        DrawCmd::Border { outer, .. } => *outer,
        DrawCmd::Image { dst, .. } | DrawCmd::BackgroundImage { dst, .. } => *dst,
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
                let reach = spread.max(0.0) + blur.max(0.0) * 3.0 + 1.0;
                rect.inflate(Edges::all(reach)).translate(*offset)
            }
        }
        DrawCmd::Glyphs { origin, runs, .. } => {
            let width: f32 = runs.iter().map(|r| r.width()).sum();
            let em = runs.iter().map(|r| r.em).fold(0.0f32, f32::max);
            let m = em * GLYPH_MARGIN_EM;
            Rect::new(
                origin.x - m,
                origin.y - em - m,
                width + 2.0 * m,
                em + 2.0 * m,
            )
        }
        DrawCmd::DecorationLine(l) => {
            let reach = l.thickness * 2.0 + l.wave_amplitude.unwrap_or(l.thickness) + 1.0;
            Rect::from_ltrb(
                l.p0.x.min(l.p1.x),
                l.p0.y.min(l.p1.y),
                l.p0.x.max(l.p1.x),
                l.p0.y.max(l.p1.y),
            )
            .inflate(Edges::all(reach))
        }
        DrawCmd::FillPath { path, .. } => path.ink(None),
        DrawCmd::StrokePath { path, stroke, .. } => path.ink(Some(stroke)),
        // the string fallback: its extent is CoreText's to say
        DrawCmd::Text { .. } => return None,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_geom::Point;
    use rwg_gfx::{Canvas, Corners, RecordingCanvas};
    use rwg_value::Color;

    const RED: Color = Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };

    fn layers(f: impl FnOnce(&mut RecordingCanvas)) -> Vec<Layer> {
        let mut rec = RecordingCanvas::new(rwg_geom::Size::new(100.0, 100.0));
        f(&mut rec);
        opacity_layers(rec.finish().iter())
    }

    fn list(f: impl FnOnce(&mut RecordingCanvas)) -> Vec<Option<Rect>> {
        layers(f).iter().map(|l| l.bounds).collect()
    }

    #[test]
    fn a_group_of_one_drawing_is_single() {
        let l = layers(|c| {
            c.push_opacity(0.5);
            c.fill_rect(Rect::new(0.0, 0.0, 5.0, 5.0), RED);
            c.pop_opacity();
            c.push_opacity(0.5);
            c.fill_rect(Rect::new(0.0, 0.0, 5.0, 5.0), RED);
            c.fill_rect(Rect::new(2.0, 2.0, 5.0, 5.0), RED);
            c.pop_opacity();
            c.push_opacity(0.5);
            c.push_clip_rect(Rect::new(0.0, 0.0, 5.0, 5.0), Corners::default());
            c.fill_rect(Rect::new(0.0, 0.0, 5.0, 5.0), RED);
            c.pop_clip();
            c.pop_opacity();
        });
        assert_eq!(
            l.iter().map(|l| l.single).collect::<Vec<_>>(),
            [true, false, false]
        );
    }

    #[test]
    fn a_group_is_as_big_as_what_it_draws() {
        let b = list(|c| {
            c.push_opacity(0.5);
            c.fill_rect(Rect::new(10.0, 10.0, 20.0, 5.0), RED);
            c.fill_round_rect(Rect::new(40.0, 0.0, 10.0, 10.0), Corners::uniform(2.0), RED);
            c.pop_opacity();
        });
        assert_eq!(b, [Some(Rect::new(10.0, 0.0, 40.0, 15.0))]);
    }

    #[test]
    fn transforms_clips_shadows_and_nesting_count() {
        let b = list(|c| {
            c.push_transform(Affine::translate(50.0, 0.0));
            c.push_opacity(0.5);
            // in the group's own space, where it's pushed
            c.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), RED);
            c.push_transform(Affine::translate(0.0, 20.0));
            c.push_opacity(0.5);
            c.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), RED);
            c.pop_opacity();
            c.pop_transform();
            c.pop_opacity();
            c.pop_transform();
            c.push_clip_rect(Rect::new(0.0, 0.0, 5.0, 5.0), Corners::default());
            c.push_opacity(0.5);
            c.fill_rect(Rect::new(0.0, 0.0, 50.0, 50.0), RED);
            c.pop_opacity();
            c.pop_clip();
            c.push_opacity(0.5);
            c.box_shadow(
                Rect::new(10.0, 10.0, 10.0, 10.0),
                Corners::default(),
                RED,
                Point::new(2.0, 0.0),
                4.0,
                0.0,
                false,
            );
            c.pop_opacity();
        });
        assert_eq!(
            b[0],
            Some(Rect::new(0.0, 0.0, 10.0, 30.0)),
            "outer, with the inner"
        );
        assert_eq!(
            b[1],
            Some(Rect::new(0.0, 0.0, 10.0, 10.0)),
            "inner, in its own space"
        );
        assert_eq!(b[2], Some(Rect::new(0.0, 0.0, 5.0, 5.0)), "clipped");
        let s = b[3].unwrap();
        assert!(s.x < 0.0 && s.right() > 30.0, "the blur's reach: {s:?}");
    }

    #[test]
    fn an_unknown_extent_leaves_the_group_unbounded() {
        let run = rwg_gfx::TextRun {
            text: "x".into(),
            font_family: "system-ui".into(),
            font_size: 12.0,
            font_weight: 400,
            italic: false,
            color: RED,
            letter_spacing: 0.0,
            wrap_width: None,
            align: 0,
            line_height: 14.0,
            underline: false,
            line_through: false,
        };
        let b = list(|c| {
            c.push_opacity(0.5);
            c.fill_rect(Rect::new(0.0, 0.0, 5.0, 5.0), RED);
            c.draw_text(Point::new(0.0, 0.0), &run);
            c.pop_opacity();
            c.push_opacity(0.5);
            c.pop_opacity();
        });
        assert_eq!(b[0], None);
        assert_eq!(b[1], Some(Rect::new(0.0, 0.0, 0.0, 0.0)), "an empty group");
    }
}
