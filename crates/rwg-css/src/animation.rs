//! `@keyframes` and `animation-*` (CSS Animations) - ADR-0097. Parsing and
//! the computed lists only; the engine runs them.

use byteyarn::Yarn;
use rwg_value::names::ident;

use crate::properties::{LonghandDecl, Setter};
use crate::tokenizer::{Token, tokenize};
use crate::transition::Easing;

/// One `@keyframes` rule, flattened: an entry per offset, sorted, each
/// with its declarations and its own `animation-timing-function` (which
/// governs the segment from it to the next keyframe).
#[derive(Clone, Debug, Default)]
pub struct Keyframes {
    pub frames: Vec<Keyframe>,
}

#[derive(Clone, Debug)]
pub struct Keyframe {
    /// 0..=1
    pub offset: f32,
    /// the declarations, `animation-*` ones and `!important` ones dropped
    /// (CSS Animations: ignored inside a keyframe)
    pub decls: Vec<LonghandDecl>,
    pub timing: Option<Easing>,
}

/// Parse a `@keyframes` body: `from` / `to` / percentage selectors (a
/// comma list shares a block), each with a declaration block. Keyframes at
/// the same offset merge, later declarations winning. `None` for a body
/// with no valid keyframe.
pub fn parse_keyframes(body: &str) -> Option<Keyframes> {
    let mut frames: Vec<Keyframe> = Vec::new();
    let mut rest = body;
    while let Some(open) = rest.find('{') {
        let selectors = &rest[..open];
        let close = open + rest[open..].find('}')?;
        let block = &rest[open + 1..close];
        rest = &rest[close + 1..];
        let Some(offsets) = selectors
            .split(',')
            .map(|s| keyframe_offset(s.trim()))
            .collect::<Option<Vec<f32>>>()
        else {
            continue; // an invalid selector drops its whole block
        };
        let mut decls = crate::parser::parse_inline_style(block);
        let mut timing = None;
        decls.retain(|d| match &d.setter {
            Setter::AnimationTimingFunction(t) => {
                timing = t.first().cloned();
                false
            }
            s => !d.important && !s.is_animation(),
        });
        for offset in offsets {
            match frames.iter_mut().find(|f| f.offset == offset) {
                Some(f) => {
                    f.decls.extend(decls.iter().cloned());
                    if timing.is_some() {
                        f.timing = timing.clone();
                    }
                }
                None => frames.push(Keyframe {
                    offset,
                    decls: decls.clone(),
                    timing: timing.clone(),
                }),
            }
        }
    }
    frames.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    (!frames.is_empty()).then_some(Keyframes { frames })
}

/// `from` -> 0, `to` -> 1, `NN%` -> NN / 100 (0..=100%).
fn keyframe_offset(s: &str) -> Option<f32> {
    match s.to_ascii_lowercase().as_str() {
        ident::FROM => Some(0.0),
        "to" => Some(1.0),
        p => {
            let v: f32 = p.strip_suffix('%')?.trim().parse().ok()?;
            (0.0..=100.0).contains(&v).then_some(v / 100.0)
        }
    }
}

/// `animation-direction`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationDirection {
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

/// `animation-fill-mode`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillMode {
    None,
    Forwards,
    Backwards,
    Both,
}

impl FillMode {
    pub fn backwards(self) -> bool {
        matches!(self, FillMode::Backwards | FillMode::Both)
    }
    pub fn forwards(self) -> bool {
        matches!(self, FillMode::Forwards | FillMode::Both)
    }
}

/// The computed `animation-*` lists (ADR-0097): the entries line up by
/// index with `name`; the others repeat cyclically ([`Self::get`]).
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationStyle {
    /// `None` = `none` (that slot runs nothing)
    pub name: Vec<Option<Yarn>>,
    /// ms
    pub duration: Vec<f32>,
    pub timing: Vec<Easing>,
    /// ms, may be negative
    pub delay: Vec<f32>,
    /// `f32::INFINITY` = `infinite`
    pub iteration_count: Vec<f32>,
    pub direction: Vec<AnimationDirection>,
    pub fill_mode: Vec<FillMode>,
    /// `paused`
    pub paused: Vec<bool>,
}

impl Default for AnimationStyle {
    /// The initial values: `none 0s ease 0s 1 normal none running`.
    fn default() -> Self {
        AnimationStyle {
            name: vec![None],
            duration: vec![0.0],
            timing: vec![Easing::EASE],
            delay: vec![0.0],
            iteration_count: vec![1.0],
            direction: vec![AnimationDirection::Normal],
            fill_mode: vec![FillMode::None],
            paused: vec![false],
        }
    }
}

/// One animation's parameters ([`AnimationStyle::get`]).
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationParams<'a> {
    pub name: &'a str,
    pub duration: f32,
    pub timing: &'a Easing,
    pub delay: f32,
    pub iteration_count: f32,
    pub direction: AnimationDirection,
    pub fill_mode: FillMode,
    pub paused: bool,
}

impl AnimationStyle {
    /// Entry `i`'s parameters, `None` for a `none` slot.
    pub fn get(&self, i: usize) -> Option<AnimationParams<'_>> {
        fn at<T>(v: &[T], i: usize) -> Option<&T> {
            v.get(i % v.len().max(1))
        }
        Some(AnimationParams {
            name: self.name.get(i)?.as_deref()?,
            duration: at(&self.duration, i).copied().unwrap_or(0.0),
            timing: at(&self.timing, i).unwrap_or(&Easing::EASE),
            delay: at(&self.delay, i).copied().unwrap_or(0.0),
            iteration_count: at(&self.iteration_count, i).copied().unwrap_or(1.0),
            direction: at(&self.direction, i)
                .copied()
                .unwrap_or(AnimationDirection::Normal),
            fill_mode: at(&self.fill_mode, i).copied().unwrap_or(FillMode::None),
            paused: at(&self.paused, i).copied().unwrap_or(false),
        })
    }

    /// Whether any slot names an animation.
    pub fn any(&self) -> bool {
        self.name.iter().any(Option::is_some)
    }
}

// --- parsing ----------------------------------------------------------------

fn significant(value: &str) -> Vec<Token<'_>> {
    tokenize(value)
        .into_iter()
        .filter(|t| !matches!(t, Token::Whitespace | Token::Eof))
        .collect()
}

fn comma_items<'a, 'i>(toks: &'a [Token<'i>]) -> Vec<&'a [Token<'i>]> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    for (i, t) in toks.iter().enumerate() {
        match t {
            Token::Function(_) | Token::LParen => depth += 1,
            Token::RParen => depth = depth.saturating_sub(1),
            Token::Comma if depth == 0 => {
                out.push(&toks[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&toks[start..]);
    out
}

fn time_ms(t: &Token) -> Option<f32> {
    match t {
        Token::Dimension { value, unit } => match unit.to_ascii_lowercase().as_str() {
            ident::S => Some(*value as f32 * 1000.0),
            ident::MS => Some(*value as f32),
            _ => None,
        },
        _ => None,
    }
}

fn direction_of(s: &str) -> Option<AnimationDirection> {
    Some(match s {
        "normal" => AnimationDirection::Normal,
        "reverse" => AnimationDirection::Reverse,
        "alternate" => AnimationDirection::Alternate,
        "alternate-reverse" => AnimationDirection::AlternateReverse,
        _ => return None,
    })
}

fn fill_of(s: &str) -> Option<FillMode> {
    Some(match s {
        ident::NONE => FillMode::None,
        "forwards" => FillMode::Forwards,
        ident::BACKWARDS => FillMode::Backwards,
        "both" => FillMode::Both,
        _ => return None,
    })
}

fn name_of(s: &str) -> Option<Option<Yarn>> {
    match s.to_ascii_lowercase().as_str() {
        ident::NONE => Some(None),
        "initial" | "inherit" | "unset" | ident::DEFAULT => None,
        _ => Some(Some(Yarn::from_string(s.to_string()))),
    }
}

fn each<T>(value: &str, f: impl Fn(&[Token]) -> Option<T>) -> Option<Vec<T>> {
    let toks = significant(value);
    comma_items(&toks).iter().map(|i| f(i)).collect()
}

pub fn parse_name_list(value: &str) -> Option<Vec<Option<Yarn>>> {
    each(value, |i| match i {
        [Token::Ident(n)] => name_of(n),
        [Token::QuotedString(n)] => Some(Some(Yarn::from_string(n.to_string()))),
        _ => None,
    })
}

pub fn parse_time_list(value: &str, allow_negative: bool) -> Option<Vec<f32>> {
    each(value, |i| match i {
        [t] => time_ms(t).filter(|ms| allow_negative || *ms >= 0.0),
        _ => None,
    })
}

pub fn parse_iteration_list(value: &str) -> Option<Vec<f32>> {
    each(value, |i| match i {
        [Token::Ident(n)] if n.eq_ignore_ascii_case("infinite") => Some(f32::INFINITY),
        [Token::Number { value, .. }] if *value >= 0.0 => Some(*value as f32),
        _ => None,
    })
}

pub fn parse_direction_list(value: &str) -> Option<Vec<AnimationDirection>> {
    each(value, |i| match i {
        [Token::Ident(n)] => direction_of(&n.to_ascii_lowercase()),
        _ => None,
    })
}

pub fn parse_fill_list(value: &str) -> Option<Vec<FillMode>> {
    each(value, |i| match i {
        [Token::Ident(n)] => fill_of(&n.to_ascii_lowercase()),
        _ => None,
    })
}

pub fn parse_play_state_list(value: &str) -> Option<Vec<bool>> {
    each(value, |i| match i {
        [Token::Ident(n)] => match n.to_ascii_lowercase().as_str() {
            "running" => Some(false),
            "paused" => Some(true),
            _ => None,
        },
        _ => None,
    })
}

/// The `animation` shorthand: a comma list of
/// `<duration> || <easing> || <delay> || <iteration-count> || <direction>
/// || <fill-mode> || <play-state> || [ none | <name> ]`. A keyword that
/// could be either is taken as the keyword; the name is what's left.
pub fn parse_shorthand(value: &str) -> Option<AnimationStyle> {
    let toks = significant(value);
    let mut st = AnimationStyle {
        name: Vec::new(),
        duration: Vec::new(),
        timing: Vec::new(),
        delay: Vec::new(),
        iteration_count: Vec::new(),
        direction: Vec::new(),
        fill_mode: Vec::new(),
        paused: Vec::new(),
    };
    for item in comma_items(&toks) {
        let (mut dur, mut delay, mut timing, mut count) = (None, None, None, None);
        let (mut dir, mut fill, mut play, mut name) = (None, None, None, None);
        let mut rest = item;
        while let Some(t) = rest.first() {
            if let Some(ms) = time_ms(t) {
                if dur.is_none() {
                    if ms < 0.0 {
                        return None;
                    }
                    dur = Some(ms);
                } else if delay.is_none() {
                    delay = Some(ms);
                } else {
                    return None;
                }
                rest = &rest[1..];
                continue;
            }
            if timing.is_none()
                && let Some((e, after)) = crate::transition::parse_easing_prefix(rest)
            {
                timing = Some(e);
                rest = after;
                continue;
            }
            match t {
                Token::Number { value, .. } if count.is_none() && *value >= 0.0 => {
                    count = Some(*value as f32)
                }
                Token::Ident(n) => {
                    let l = n.to_ascii_lowercase();
                    if l == "infinite" && count.is_none() {
                        count = Some(f32::INFINITY);
                    } else if let (Some(d), None) = (direction_of(&l), dir) {
                        dir = Some(d);
                    } else if let (Some(f), None, false) = (fill_of(&l), fill, l == ident::NONE) {
                        fill = Some(f);
                    } else if (l == "running" || l == "paused") && play.is_none() {
                        play = Some(l == "paused");
                    } else if name.is_none() {
                        name = Some(name_of(n)?);
                    } else if l == ident::NONE && fill.is_none() {
                        // `none` twice: the second one is the fill mode
                        fill = Some(FillMode::None);
                    } else {
                        return None;
                    }
                }
                Token::QuotedString(n) if name.is_none() => {
                    name = Some(Some(Yarn::from_string(n.to_string())))
                }
                _ => return None,
            }
            rest = &rest[1..];
        }
        st.name.push(name.unwrap_or(None));
        st.duration.push(dur.unwrap_or(0.0));
        st.timing.push(timing.unwrap_or(Easing::EASE));
        st.delay.push(delay.unwrap_or(0.0));
        st.iteration_count.push(count.unwrap_or(1.0));
        st.direction.push(dir.unwrap_or(AnimationDirection::Normal));
        st.fill_mode.push(fill.unwrap_or(FillMode::None));
        st.paused.push(play.unwrap_or(false));
    }
    Some(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyframes_parse_flatten_and_sort() {
        let k = parse_keyframes(
            "to { opacity: 1 } from, 50% { opacity: 0; animation-timing-function: linear } \
             50% { color: red } 120% { opacity: 9 } 25% { opacity: 0.5 !important }",
        )
        .unwrap();
        let offs: Vec<f32> = k.frames.iter().map(|f| f.offset).collect();
        assert_eq!(offs, [0.0, 0.25, 0.5, 1.0], "120% is invalid");
        assert_eq!(k.frames[0].timing, Some(Easing::Linear));
        assert_eq!(k.frames[2].decls.len(), 2, "50% merged: opacity + color");
        assert!(k.frames[1].decls.is_empty(), "!important is ignored");
        assert!(parse_keyframes("").is_none());
    }

    #[test]
    fn shorthand_and_longhands() {
        let a =
            parse_shorthand("spin 2s linear infinite, 300ms ease-out 100ms 3 alternate both fade")
                .unwrap();
        let p = a.get(0).unwrap();
        assert_eq!((p.name, p.duration), ("spin", 2000.0));
        assert_eq!(p.iteration_count, f32::INFINITY);
        assert_eq!(p.timing, &Easing::Linear);
        let q = a.get(1).unwrap();
        assert_eq!((q.name, q.delay, q.iteration_count), ("fade", 100.0, 3.0));
        assert_eq!(q.direction, AnimationDirection::Alternate);
        assert_eq!(q.fill_mode, FillMode::Both);
        // keyword names lose to the keyword
        let a = parse_shorthand("1s reverse").unwrap();
        assert!(a.get(0).is_none(), "`reverse` is the direction; no name");
        let a = parse_shorthand("1s none").unwrap();
        assert!(a.get(0).is_none());
        assert!(!parse_shorthand("none").unwrap().any());
        // longhands
        assert_eq!(
            parse_iteration_list("2, infinite").unwrap(),
            [2.0, f32::INFINITY]
        );
        assert_eq!(parse_play_state_list("paused").unwrap(), [true]);
        assert_eq!(
            parse_fill_list("forwards, none").unwrap(),
            [FillMode::Forwards, FillMode::None]
        );
        assert!(parse_time_list("-1s", false).is_none());
        let names = parse_name_list("a, none, \"b c\"").unwrap();
        assert_eq!(names.len(), 3);
        assert!(names[1].is_none());
    }
}
