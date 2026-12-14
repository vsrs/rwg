//! CSS animations: `@keyframes` turned into per-property tracks, and a
//! running animation's timing (ADR-0097).

use super::*;
use rwg_value::names::ident;

/// One property's keyframes in a CSS animation: `(offset, value, the
/// timing function of the segment that starts here)`, sorted, with 0 and
/// 1 always present.
#[derive(Clone, Debug)]
pub(crate) struct Track {
    pub(crate) prop: AnimProp,
    pub(crate) frames: Vec<(f32, AnimValue, Option<Easing>)>,
}

/// `el.animate()`'s options (ADR-0102).
#[derive(Clone, Debug)]
#[cfg(feature = "script")]
pub(crate) struct ScriptAnimParams {
    pub(crate) duration: f32,
    pub(crate) delay: f32,
    pub(crate) easing: Easing,
    pub(crate) iterations: f32,
    pub(crate) direction: rwg_css::animation::AnimationDirection,
    pub(crate) fill: rwg_css::animation::FillMode,
}

/// A running CSS animation (ADR-0097).
#[derive(Clone, Debug)]
pub(crate) struct CssAnim {
    /// `el.animate()`'s id (ADR-0102); 0 for a CSS animation
    #[cfg(feature = "script")]
    pub(crate) script_id: u64,
    pub(crate) name: Rc<str>,
    pub(crate) keyframes: Rc<rwg_css::animation::Keyframes>,
    /// what the tracks were built from: rebuilt when the base changes
    pub(crate) built_from: Rc<ComputedStyle>,
    pub(crate) tracks: Vec<Track>,
    /// ms on the animation clock; the delay counts from here
    pub(crate) start: f64,
    /// `animation-play-state: paused` since this time
    pub(crate) paused_at: Option<f64>,
    pub(crate) duration: f32,
    pub(crate) delay: f32,
    pub(crate) iterations: f32,
    pub(crate) direction: rwg_css::animation::AnimationDirection,
    pub(crate) fill: rwg_css::animation::FillMode,
    pub(crate) timing: Easing,
    /// events fired so far: `animationstart`, the last iteration seen,
    /// `animationend`
    pub(crate) started: bool,
    pub(crate) iteration: f64,
    pub(crate) ended: bool,
}

/// A CSS animation's phase at a time.
pub(super) enum AnimPhase {
    Before,
    /// the iteration index and the progress within it, 0..=1, not yet
    /// directed
    Active(f64, f32),
    After,
}

impl CssAnim {
    pub(super) fn active_duration(&self) -> f64 {
        self.duration.max(0.0) as f64 * self.iterations as f64
    }

    /// Local time: from the end of the delay, frozen while paused.
    pub(super) fn local(&self, now: f64) -> f64 {
        self.paused_at.unwrap_or(now) - self.start - self.delay as f64
    }

    pub(super) fn phase(&self, now: f64) -> AnimPhase {
        let t = self.local(now);
        if t < 0.0 {
            return AnimPhase::Before;
        }
        let active = self.active_duration();
        if t >= active {
            return AnimPhase::After;
        }
        let d = self.duration.max(0.0) as f64;
        let overall = t / d;
        let iteration = overall.floor();
        AnimPhase::Active(iteration, (overall - iteration) as f32)
    }

    /// `p` within iteration `i`, turned around for a reversed iteration.
    pub(super) fn directed(&self, i: f64, p: f32) -> f32 {
        use rwg_css::animation::AnimationDirection as D;
        let odd = (i as i64) % 2 == 1;
        let reversed = match self.direction {
            D::Normal => false,
            D::Reverse => true,
            D::Alternate => odd,
            D::AlternateReverse => !odd,
        };
        if reversed { 1.0 - p } else { p }
    }

    /// The directed progress the animation applies at `now`, or `None`
    /// when it has no effect (outside its active interval, not filling).
    pub(super) fn progress(&self, now: f64) -> Option<f32> {
        match self.phase(now) {
            AnimPhase::Before => self.fill.backwards().then(|| self.directed(0.0, 0.0)),
            AnimPhase::Active(i, p) => Some(self.directed(i, p)),
            AnimPhase::After => self.fill.forwards().then(|| {
                // the end of the last (possibly partial) iteration
                let n = self.iterations.max(0.0) as f64;
                if n == 0.0 {
                    return self.directed(0.0, 0.0);
                }
                let last = (n.ceil() - 1.0).max(0.0);
                let frac = (n - last) as f32;
                self.directed(last, if frac > 0.0 { frac } else { 1.0 })
            }),
        }
    }

    /// Lay its tracks' values at `now` over `cs`.
    pub(super) fn apply(&self, cs: &mut ComputedStyle, now: f64) {
        let Some(p) = self.progress(now) else { return };
        for t in &self.tracks {
            let f = &t.frames;
            let i = f[..f.len() - 1]
                .iter()
                .rposition(|(o, ..)| *o <= p)
                .unwrap_or(0);
            let ((o0, v0, e0), (o1, v1, _)) = (&f[i], &f[i + 1]);
            let local = if o1 > o0 { (p - o0) / (o1 - o0) } else { 1.0 };
            let eased = e0.as_ref().unwrap_or(&self.timing).eval(local);
            t.prop.set(cs, v0.lerp(v1, eased));
        }
    }

    /// The properties it animates.
    pub(super) fn props(&self) -> impl Iterator<Item = AnimProp> + '_ {
        self.tracks.iter().map(|t| t.prop)
    }

    /// When it next needs a frame after `after` (ADR-0145): the end of its
    /// delay, the next point a track's value changes, the end of the
    /// iteration (`animationiteration`) or of the animation
    /// (`animationend`); `None` when paused or done.
    pub(super) fn next_change(&self, after: f64) -> Option<f64> {
        if self.paused_at.is_some() {
            return None;
        }
        let base = self.start + self.delay as f64;
        match self.phase(after) {
            AnimPhase::Before => Some(base),
            AnimPhase::After => (!self.ended).then_some(after),
            AnimPhase::Active(i, p) => {
                let d = self.duration.max(0.0) as f64;
                let iter_end = (base + (i + 1.0) * d).min(base + self.active_duration());
                let up = self.directed(i, 0.0) < self.directed(i, 1.0);
                let dp = self.directed(i, p);
                let tracks = self.tracks.iter().filter_map(|t| {
                    let q = t.next_change(dp, up, &self.timing)?;
                    let p_next = if up { q } else { 1.0 - q };
                    Some((base + (i + p_next as f64) * d).max(after))
                });
                tracks.chain([iter_end]).min_by(|a, b| a.total_cmp(b))
            }
        }
    }
}

impl Track {
    /// The directed progress at which its value next changes, from `dp`
    /// moving `up` (or down) - across keyframes that hold the value;
    /// `None` when it holds to the iteration's end (ADR-0145).
    pub(super) fn next_change(&self, dp: f32, up: bool, timing: &Easing) -> Option<f32> {
        let f = &self.frames;
        let last = f.len().checked_sub(2)?;
        let mut i = f[..=last].iter().rposition(|(o, ..)| *o <= dp).unwrap_or(0);
        if !up && i > 0 && dp <= f[i].0 {
            i -= 1; // moving down from a keyframe: the stretch below it
        }
        let mut entering = false;
        loop {
            let ((o0, v0, e0), (o1, v1, _)) = (&f[i], &f[i + 1]);
            let span = o1 - o0;
            let e = e0.as_ref().unwrap_or(timing);
            if span > 0.0 && v0 != v1 {
                if entering && matches!(e, Easing::Steps(..)) {
                    // a step may jump right where it starts
                    return Some(if up { *o0 } else { *o1 });
                }
                let local = if entering {
                    if up { 0.0 } else { 1.0 }
                } else {
                    ((dp - o0) / span).clamp(0.0, 1.0)
                };
                if let Some(x) = segment_change(e, v0, v1, local, up) {
                    return Some(o0 + x * span);
                }
            }
            // it holds to this stretch's end: on to the next one
            if up {
                if i == last {
                    return None;
                }
                i += 1;
            } else {
                if i == 0 {
                    return None;
                }
                i -= 1;
            }
            entering = true;
        }
    }
}

/// The tracks of `keyframes` against an element's cascaded style: each
/// keyframe's declarations laid over `base` (the cascade's way, ADR-0097),
/// a track per property some keyframe changes; a missing 0% / 100% takes
/// the base value.
pub(super) fn build_tracks(
    keyframes: &rwg_css::animation::Keyframes,
    base: &ComputedStyle,
    stylist: &rwg_css::cascade::Stylist,
    parent_fs: f32,
) -> Vec<Track> {
    let styles: Vec<(f32, ComputedStyle, Option<Easing>)> = keyframes
        .frames
        .iter()
        .map(|k| {
            (
                k.offset,
                stylist.apply_keyframe(base, parent_fs, &k.decls),
                k.timing.clone(),
            )
        })
        .collect();
    let mut tracks = Vec::new();
    for prop in AnimProp::ALL {
        let base_v = prop.get(base);
        let mut frames: Vec<(f32, AnimValue, Option<Easing>)> = Vec::new();
        for (o, cs, e) in &styles {
            let v = prop.get(cs);
            // a keyframe that doesn't mention the property leaves it at the
            // base value: not a keyframe for this track
            if v == base_v && !keyframes_mention(keyframes, *o, prop) {
                continue;
            }
            frames.push((*o, v, e.clone()));
        }
        if frames.is_empty() {
            continue;
        }
        if frames[0].0 > 0.0 {
            frames.insert(0, (0.0, base_v.clone(), None));
        }
        if frames.last().is_some_and(|f| f.0 < 1.0) {
            frames.push((1.0, base_v, None));
        }
        tracks.push(Track { prop, frames });
    }
    tracks
}

/// Whether the keyframe at `offset` declares a property `prop` reads -
/// one restating the base value is still a keyframe for it.
pub(super) fn keyframes_mention(
    k: &rwg_css::animation::Keyframes,
    offset: f32,
    prop: AnimProp,
) -> bool {
    k.frames.iter().filter(|f| f.offset == offset).any(|f| {
        f.decls.iter().any(|d| {
            let name = setter_name(&d.setter);
            name.is_some_and(|n| prop.names().contains(&n))
        })
    })
}

/// The longhand a keyframe setter sets, as transition / animation names
/// go - enough to tell whether a keyframe mentions a property.
pub(super) fn setter_name(s: &rwg_css::properties::Setter) -> Option<&'static str> {
    use rwg_css::properties::{Setter as S, Side};
    let side =
        |sd: &Side, t: &'static str, r: &'static str, b: &'static str, l: &'static str| match sd {
            Side::Top => t,
            Side::Right => r,
            Side::Bottom => b,
            Side::Left => l,
        };
    Some(match s {
        S::Opacity(_) => "opacity",
        S::Color(_) => ident::COLOR,
        S::BackgroundColor(_) => "background-color",
        S::BorderColorSide(sd, _) => side(
            sd,
            "border-top-color",
            "border-right-color",
            "border-bottom-color",
            "border-left-color",
        ),
        S::OutlineColor(_) => "outline-color",
        S::OutlineWidth(_) => "outline-width",
        S::OutlineOffset(_) => "outline-offset",
        S::ScrollbarColor(..) => "scrollbar-color",
        S::CaretColor(_) => "caret-color",
        S::BorderRadius(_) => "border-radius",
        S::Width(_) => ident::WIDTH,
        S::Height(_) => ident::HEIGHT,
        S::MinWidth(_) => "min-width",
        S::MinHeight(_) => "min-height",
        S::MaxWidth(_) => "max-width",
        S::MaxHeight(_) => "max-height",
        S::Margin(sd, _) => side(
            sd,
            "margin-top",
            "margin-right",
            "margin-bottom",
            "margin-left",
        ),
        S::Padding(sd, _) => side(
            sd,
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ),
        S::Inset(sd, _) => side(sd, "top", "right", "bottom", "left"),
        S::BorderWidth(sd, _) => side(
            sd,
            "border-top-width",
            "border-right-width",
            "border-bottom-width",
            "border-left-width",
        ),
        S::FlexGrow(_) => "flex-grow",
        S::FlexShrink(_) => "flex-shrink",
        S::FlexBasis(_) => "flex-basis",
        S::RowGap(_) => "row-gap",
        S::ColumnGap(_) => "column-gap",
        S::FontSize(_) => "font-size",
        S::FontWeight(_) => "font-weight",
        S::LetterSpacing(_) => "letter-spacing",
        S::LineHeightP(_) => "line-height",
        S::TextIndent(_) => "text-indent",
        S::Raw(k, _) if k == ident::TRANSFORM => ident::TRANSFORM,
        S::Raw(k, _) if k == ident::BOX_SHADOW => ident::BOX_SHADOW,
        S::Pending(name, _) => match name.as_str() {
            ident::TRANSFORM => ident::TRANSFORM,
            ident::BOX_SHADOW => ident::BOX_SHADOW,
            "opacity" => "opacity",
            ident::COLOR => ident::COLOR,
            "background-color" => "background-color",
            ident::WIDTH => ident::WIDTH,
            ident::HEIGHT => ident::HEIGHT,
            _ => return None,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::setter_name;

    /// A keyframe's declaration names the property it sets - the name a
    /// transition or an implicit keyframe looks for - longhands and the
    /// sides of the box shorthands alike.
    #[test]
    fn a_declaration_names_its_property() {
        for (prop, value) in [
            ("opacity", "0.5"),
            ("color", "red"),
            ("background-color", "red"),
            ("border-top-color", "red"),
            ("border-right-color", "red"),
            ("border-bottom-color", "red"),
            ("border-left-color", "red"),
            ("outline-color", "red"),
            ("outline-width", "2px"),
            ("outline-offset", "2px"),
            ("caret-color", "red"),
            ("width", "10px"),
            ("height", "10px"),
            ("min-width", "10px"),
            ("min-height", "10px"),
            ("max-width", "10px"),
            ("max-height", "10px"),
            ("margin-top", "1px"),
            ("margin-right", "1px"),
            ("margin-bottom", "1px"),
            ("margin-left", "1px"),
            ("padding-top", "1px"),
            ("padding-right", "1px"),
            ("padding-bottom", "1px"),
            ("padding-left", "1px"),
            ("top", "1px"),
            ("right", "1px"),
            ("bottom", "1px"),
            ("left", "1px"),
            ("border-top-width", "1px"),
            ("border-right-width", "1px"),
            ("border-bottom-width", "1px"),
            ("border-left-width", "1px"),
            ("flex-grow", "2"),
            ("flex-shrink", "2"),
            ("flex-basis", "10px"),
            ("row-gap", "4px"),
            ("column-gap", "4px"),
            ("font-size", "20px"),
            ("font-weight", "700"),
            ("letter-spacing", "1px"),
            ("line-height", "20px"),
            ("text-indent", "4px"),
            ("transform", "rotate(10deg)"),
            ("box-shadow", "0 0 2px red"),
            ("border-radius", "4px"),
            // var() waits for the cascade: still named
            ("width", "var(--w)"),
            ("color", "var(--c)"),
        ] {
            let mut out = Vec::new();
            rwg_css::properties::parse_declaration(prop, value, false, &mut out);
            assert!(!out.is_empty(), "{prop}: {value}");
            assert_eq!(setter_name(&out[0].setter), Some(prop), "{prop}: {value}");
        }
        // what an animation doesn't interpolate has no name here
        let mut out = Vec::new();
        rwg_css::properties::parse_declaration("display", "flex", false, &mut out);
        assert_eq!(setter_name(&out[0].setter), None);
        let mut out = Vec::new();
        rwg_css::properties::parse_declaration("filter", "blur(2px)", false, &mut out);
        assert_eq!(setter_name(&out[0].setter), None);
    }
}
