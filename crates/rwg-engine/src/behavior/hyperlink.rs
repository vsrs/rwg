//! The `hyperlink` behavior: `<a href>` - anchor scrolling and the
//! `navigate` request.

use super::*;
use rwg_value::names::ident;

/// `<a href>` - anchor navigation (ADR-0034 / roadmap). A left `click`,
/// middle-button `auxclick`, or `Enter` on the focused link:
///
/// * plain left/Enter and `href` = `#id` / `#` / `#top` -> scroll that target
///   into view; **no** event, no navigation. Suppressed by `preventDefault()`
///   on the activating event.
/// * otherwise (a real URL, or any modified / middle click) -> a bubbling,
///   cancelable `"navigate"` event (target = the `<a>`, carrying the click's
///   [`MouseData`](crate::events) so a listener sees the button / modifiers).
///   If nothing calls `preventDefault()`, the built-in default logs it
///   ([`Document::navigate_default`](crate::Document)). **Not** a navigation
///   seam - no URL load, no history; a host routes by adding its own
///   `navigate` listener.
pub(crate) struct Hyperlink;

impl Behavior for Hyperlink {
    fn wants_event(&self, ty: &EventType) -> bool {
        ty.is(EventKind::Click) || ty.is(EventKind::AuxClick) || ty.is(EventKind::KeyDown)
    }
    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        if event.is(EventKind::KeyDown) && !event.key().is_some_and(|k| k.key.is(NamedKey::Enter)) {
            return;
        }
        let Some(href) = ctx.dom().get_attribute(node, ident::HREF) else {
            return;
        };
        let href = href.trim().to_string();
        if href.is_empty() {
            return;
        }
        // a modified or middle click means "open elsewhere" - never the
        // in-engine `#anchor` scroll; always emit `navigate`.
        let md = event.mouse().copied();
        let aux = event.is(EventKind::AuxClick)
            || md.is_some_and(|m| m.mods.ctrl || m.mods.shift || m.mods.alt || m.mods.meta);
        let frag = if aux { None } else { fragment_of(&href) };
        match frag {
            Some(frag) => ctx.post_default_action(move |doc| {
                doc.scroll_to_fragment(&frag);
            }),
            None => ctx.post_default_action(move |doc| {
                let mut ev = Event::new(EventKind::Navigate, node);
                if let Some(m) = md {
                    ev = ev.with_data(crate::events::EventData::Mouse(m));
                }
                let prevented = doc.dispatch_event(ev);
                if !prevented {
                    doc.navigate_default(node, &href, aux);
                }
            }),
        }
    }
}

/// The fragment part of an `href` (everything after a leading `#`,
/// percent-decoded), or `None` when the href is a navigation rather than a
/// same-document anchor. Deliberately simple: only a literal leading `#` is a
/// fragment - `page.html#x`, `./#x`, `?q#x` all navigate (there is no base URL
/// to compare against, ADR-0034).
fn fragment_of(href: &str) -> Option<String> {
    Some(percent_decode(href.strip_prefix('#')?))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex_nibble(b[i + 1]), hex_nibble(b[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Select (ADR-0057)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Code, Document};
    use std::cell::RefCell;

    #[test]
    fn hyperlink_attaches_only_when_href_is_present() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html("<a id=a>plain</a>");
        d.pump(&mut crate::CrudeText);
        let a = d.query("#a").unwrap();
        assert!(d.behaviors_of(a).is_empty());

        d.set_attribute(a, "href", "#x");
        d.pump(&mut crate::CrudeText);
        assert_eq!(d.behaviors_of(a), vec!["hyperlink"]);

        d.remove_attribute(a, "href");
        d.pump(&mut crate::CrudeText);
        assert!(d.behaviors_of(a).is_empty());
    }

    #[test]
    fn hyperlink_anchor_scrolls_the_target_into_view() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html(
            "<style>body{margin:0} #pad{height:2000px} #sec{height:20px}</style>\
             <a id=lnk href='#sec'>go</a><div id=pad></div><div id=sec>here</div>",
        );
        d.pump(&mut crate::CrudeText);
        let lnk = d.query("#lnk").unwrap();
        assert_eq!(d.behaviors_of(lnk), vec!["hyperlink"]);
        assert_eq!(d.scroll_offset(d.document()).y, 0.0);

        d.dispatch_dom_event(lnk, EventKind::Click);
        // page scrolled down so #sec (doc y ~2020) is within the 200px viewport
        let y = d.scroll_offset(d.document()).y;
        assert!(y > 1700.0, "expected a big page scroll, got {y}");
    }

    #[test]
    fn hyperlink_navigate_bubbles_to_the_window_and_is_cancelable() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html("<div id=box><a id=lnk href='https://example.com/'>x</a></div>");
        d.pump(&mut crate::CrudeText);
        let lnk = d.query("#lnk").unwrap();

        let seen = Rc::new(RefCell::new(Vec::<String>::new()));
        let s = seen.clone();
        d.on_window(EventKind::Navigate, move |_, e| {
            s.borrow_mut().push(format!("win:{}", e.target == lnk));
        });
        let s = seen.clone();
        d.on(
            d.query("#box").unwrap(),
            EventKind::Navigate,
            move |_, _| s.borrow_mut().push("box".into()),
        );

        d.dispatch_dom_event(lnk, EventKind::Click);
        assert_eq!(*seen.borrow(), vec!["box", "win:true"]);

        // preventDefault on the click stops the navigate entirely
        seen.borrow_mut().clear();
        d.on(lnk, EventKind::Click, |_, e| e.prevent_default());
        d.dispatch_dom_event(lnk, EventKind::Click);
        assert!(seen.borrow().is_empty());
    }

    #[test]
    fn hyperlink_hit_test_resolves_a_wrapped_inline_link() {
        use crate::events::{Modifiers, MouseButton};
        use rwg_geom::Point;

        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html(
            "<style>body{margin:0} p{width:120px;font-size:16px;line-height:20px}</style>\
             <p>x <a id=lnk href='https://example.com/'>one two three four five six seven \
             eight nine</a></p>",
        );
        d.pump(&mut crate::CrudeText);
        let lnk = d.query("#lnk").unwrap();

        let fired = Rc::new(RefCell::new(0u32));
        let f = fired.clone();
        d.on_window(EventKind::Navigate, move |_, _| *f.borrow_mut() += 1);

        // "three four" sits on the second line of the wrapped link, absolute
        // rect ~ (0, 38, 83, 20) - a point in it must resolve to <a>, not <p>.
        let p = Point::new(20.0, 45.0);
        // sanity: hover resolves to the link
        d.pointer_moved(p, Modifiers::default(), 0);
        assert!(d.dom().has_state(lnk, StateKind::Hover));

        d.pointer_down(p, MouseButton::Left, Modifiers::default());
        d.pointer_up(p, MouseButton::Left, Modifiers::default());
        assert_eq!(
            *fired.borrow(),
            1,
            "click on line 2 of the wrapped link did not activate it"
        );
        assert_eq!(d.focused(), Some(lnk));
    }

    #[test]
    fn hyperlink_modified_or_middle_click_forces_navigate_over_anchor_scroll() {
        use crate::events::{Modifiers, MouseButton};
        use rwg_geom::Point;

        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html(
            "<style>body{margin:0} #pad{height:2000px} #sec{height:20px}</style>\
             <a id=lnk href='#sec'>go</a><div id=pad></div><div id=sec>x</div>",
        );
        d.pump(&mut crate::CrudeText);
        let _lnk = d.query("#lnk").unwrap();

        let seen = Rc::new(RefCell::new(Vec::<String>::new()));
        let s = seen.clone();
        d.on_window(EventKind::Navigate, move |_, e| {
            let btn = e.mouse().map(|m| m.button);
            let ctrl = e.mouse().is_some_and(|m| m.mods.ctrl);
            s.borrow_mut().push(format!("{btn:?}/ctrl={ctrl}"));
        });

        // Ctrl+left click on a fragment link -> navigate, NOT a scroll
        let p = Point::new(4.0, 4.0);
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        d.pointer_down(p, MouseButton::Left, ctrl);
        d.pointer_up(p, MouseButton::Left, ctrl);
        assert_eq!(
            d.scroll_offset(d.document()).y,
            0.0,
            "ctrl+click must not scroll"
        );
        assert_eq!(*seen.borrow(), vec!["Some(Left)/ctrl=true"]);

        // middle click -> auxclick -> navigate, still no scroll
        seen.borrow_mut().clear();
        d.pointer_down(p, MouseButton::Middle, Modifiers::default());
        d.pointer_up(p, MouseButton::Middle, Modifiers::default());
        assert_eq!(d.scroll_offset(d.document()).y, 0.0);
        assert_eq!(*seen.borrow(), vec!["Some(Middle)/ctrl=false"]);

        // a plain left click DOES do the anchor scroll (#sec is ~2000px down)
        seen.borrow_mut().clear();
        d.pointer_down(p, MouseButton::Left, Modifiers::default());
        d.pointer_up(p, MouseButton::Left, Modifiers::default());
        assert!(d.scroll_offset(d.document()).y > 1500.0);
        assert!(seen.borrow().is_empty());
    }

    #[test]
    fn hyperlink_enter_on_a_focused_link_activates_it() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html("<a id=lnk href='https://example.com/'>x</a>");
        d.pump(&mut crate::CrudeText);
        let lnk = d.query("#lnk").unwrap();
        let fired = Rc::new(RefCell::new(0u32));
        let f = fired.clone();
        d.on_window(EventKind::Navigate, move |_, _| *f.borrow_mut() += 1);

        d.set_focus(Some(lnk), true);
        d.key_down(
            NamedKey::Enter,
            Code::Enter,
            crate::events::Modifiers::default(),
            false,
        );
        assert_eq!(*fired.borrow(), 1);
        // a non-Enter key does nothing
        d.key_down('a', Code::KeyA, crate::events::Modifiers::default(), false);
        assert_eq!(*fired.borrow(), 1);
    }
}
