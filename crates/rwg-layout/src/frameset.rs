//! `<frameset cols="...">` / `<frameset rows="...">` (ADR-0184): panes in a
//! row (or a column) sized from the attribute, `<splitter>`s between them.
//! The frameset is a flex container (UA sheet); layout gives each pane its
//! track as its flex size. The engine's `frameset` behavior drags the
//! splitters and writes the attribute back.

use rwg_css::ident;
use rwg_dom::{Dom, NodeId};

/// One pane's size in `cols` / `rows`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Track {
    /// `240px` or `240`: that many px.
    Px(f32),
    /// `30%`: of the frameset's size along its axis.
    Percent(f32),
    /// `*` or `2*`: a share of what the others leave.
    Flex(f32),
}

/// `"240px, *, 30%"` (commas or spaces between) -> its tracks. A part that
/// doesn't parse is `*`.
pub fn parse_tracks(s: &str) -> Vec<Track> {
    s.split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|p| !p.is_empty())
        .map(|p| {
            if let Some(w) = p.strip_suffix('*') {
                Track::Flex(if w.is_empty() {
                    1.0
                } else {
                    w.parse().unwrap_or(1.0)
                })
            } else if let Some(v) = p.strip_suffix('%') {
                v.parse().map_or(Track::Flex(1.0), Track::Percent)
            } else {
                p.trim_end_matches("px")
                    .parse()
                    .map_or(Track::Flex(1.0), Track::Px)
            }
        })
        .collect()
}

/// The attribute text for `tracks`, as [`parse_tracks`] reads it.
pub fn format_tracks(tracks: &[Track]) -> String {
    let n = |v: f32| {
        let r = (v * 100.0).round() / 100.0;
        if r.fract() == 0.0 {
            format!("{}", r as i64)
        } else {
            format!("{r}")
        }
    };
    tracks
        .iter()
        .map(|t| match *t {
            Track::Px(v) => format!("{}px", n(v)),
            Track::Percent(v) => format!("{}%", n(v)),
            Track::Flex(1.0) => "*".to_string(),
            Track::Flex(w) => format!("{}*", n(w)),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether `id` is a `<splitter>`.
pub fn is_splitter(dom: &Dom, id: NodeId) -> bool {
    dom.node(id)
        .as_element()
        .is_some_and(|e| &*e.name == ident::SPLITTER)
}

/// Whether `id` is a `<frameset>`, and its tracks' attribute: `cols` (a
/// row of panes) or `rows` (a column).
pub fn frameset_tracks(dom: &Dom, id: NodeId) -> Option<(&str, bool)> {
    let e = dom.node(id).as_element()?;
    if &*e.name != ident::FRAMESET {
        return None;
    }
    match (e.attr(ident::COLS), e.attr(ident::ROWS)) {
        (Some(c), _) => Some((c, true)),
        (None, Some(r)) => Some((r, false)),
        (None, None) => Some(("", true)),
    }
}

/// A frameset's panes: its element children that aren't splitters.
pub fn panes(dom: &Dom, frameset: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    dom.children(frameset)
        .filter(move |&c| dom.node(c).is_element() && !is_splitter(dom, c))
}

/// `id`'s track when it's a frameset's pane with one.
pub fn pane_track(dom: &Dom, id: NodeId) -> Option<Track> {
    let parent = dom.parent(id)?;
    let (attr, _) = frameset_tracks(dom, parent)?;
    if is_splitter(dom, id) {
        return None;
    }
    let index = panes(dom, parent).position(|p| p == id)?;
    parse_tracks(attr).get(index).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_parse_and_print_back() {
        let t = parse_tracks("240px, *,30% 2*  120 junk");
        assert_eq!(
            t,
            vec![
                Track::Px(240.0),
                Track::Flex(1.0),
                Track::Percent(30.0),
                Track::Flex(2.0),
                Track::Px(120.0),
                Track::Flex(1.0),
            ]
        );
        assert_eq!(format_tracks(&t), "240px, *, 30%, 2*, 120px, *");
        assert_eq!(
            format_tracks(&[Track::Px(240.456), Track::Percent(33.333)]),
            "240.46px, 33.33%"
        );
    }
}
