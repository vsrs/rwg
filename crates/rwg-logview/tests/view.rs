//! Headless end-to-end tests: a real `Document` + `CrudeText`, a threaded
//! `MemoryDocument` answering asynchronously through a `DocumentRemote`
//! (ADR-0061/ADR-0063). Nothing here talks to a window; "on screen" means
//! the display list.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rwg_engine::{Code, CursorIcon, Document, Modifiers, MouseButton, NamedKey};
use rwg_geom::{Point, Size};
use rwg_gfx::DrawCmd;
use rwg_logview::memory::{Decorator, LineRun, MemoryDocument, MemoryOptions, MemoryWriter};
use rwg_logview::{LineAction, LineAnchor, LogPosition, LogSelection, LogViewHandle};

/// 400x200 window; the log view fills it. CrudeText at 10px: 5.2px columns.
fn setup(
    decorate: Option<Decorator>,
    options: MemoryOptions,
) -> (Document, LogViewHandle, MemoryWriter) {
    setup_css("", decorate, options)
}

/// [`setup`] with extra CSS.
fn setup_css(
    css: &str,
    decorate: Option<Decorator>,
    options: MemoryOptions,
) -> (Document, LogViewHandle, MemoryWriter) {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(&format!(
        "<style>body{{margin:0}} log-view{{height:200px;font-size:10px;line-height:12px}} \
         log-view run.err{{color:#ff0000}} log-view run.link{{cursor:pointer}} {css}</style>\
         <log-view id=log tabindex=0></log-view>"
    ));
    let views = rwg_logview::install(&mut doc);
    let node = doc.query("#log").unwrap();
    let (mem, writer) = match decorate {
        Some(d) => MemoryDocument::new(move |line: &str| d(line), options),
        None => MemoryDocument::plain(options),
    };
    let handle = views.bind(&mut doc, node, mem);
    (doc, handle, writer)
}

/// Every text string currently drawn.
fn texts(doc: &Document) -> Vec<String> {
    doc.display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, .. } => Some(run.text.to_string()),
            _ => None,
        })
        .collect()
}

fn shows(doc: &Document, s: &str) -> bool {
    texts(doc).iter().any(|t| t == s)
}

/// Pump until `cond` holds (the document answers on its own thread).
fn settle(doc: &mut Document, mut cond: impl FnMut(&Document) -> bool) -> bool {
    let mut mm = rwg_engine::CrudeText;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        doc.pump(&mut mm);
        if cond(doc) {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn lines(n: usize) -> String {
    (0..n).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn shows_the_first_screen_with_line_numbers() {
    let (mut doc, _h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(1000));
    assert!(
        settle(&mut doc, |d| shows(d, "line 0")),
        "got {:?}",
        texts(&doc)
    );
    assert!(shows(&doc, "1"), "gutter number of the first line");
    assert!(shows(&doc, "line 15"), "~16 rows of 12px fit 200px");
    assert!(!shows(&doc, "line 40"), "only the visible rows are drawn");
}

#[test]
fn wheel_scrolls_and_end_follows_the_tail() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(1000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));

    // 10 notches x 48px = 480px = 40 rows of 12px
    doc.pointer_moved(Point::new(100.0, 100.0), Modifiers::default(), 0);
    doc.wheel(Point::new(100.0, 100.0), 0.0, 480.0, Modifiers::default());
    assert!(
        settle(&mut doc, |d| shows(d, "line 40") && !shows(d, "line 0")),
        "got {:?}",
        texts(&doc)
    );
    assert_eq!(
        doc.scroll_offset(doc.document()).y,
        0.0,
        "the page itself didn't scroll"
    );

    let node = h.node();
    doc.set_focus(Some(node), true);
    doc.key_down(NamedKey::End, Code::End, Modifiers::default(), false);
    assert!(
        settle(&mut doc, |d| shows(d, "line 999")),
        "got {:?}",
        texts(&doc)
    );
    assert!(h.is_following());

    // tail -f: appended lines show up at the bottom
    w.append("fresh 1\nfresh 2\n");
    assert!(
        settle(&mut doc, |d| shows(d, "fresh 2")),
        "got {:?}",
        texts(&doc)
    );

    // scrolling up stops following
    doc.wheel(Point::new(100.0, 100.0), 0.0, -48.0, Modifiers::default());
    assert!(settle(&mut doc, |_| !h.is_following()));
    w.append("later\n");
    std::thread::sleep(Duration::from_millis(20));
    let mut mm = rwg_engine::CrudeText;
    doc.pump(&mut mm);
    doc.pump(&mut mm);
    assert!(!shows(&doc, "later"), "not following any more");
}

#[test]
fn wrap_splits_long_lines_and_numbers_only_their_first_part() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    let long = "x".repeat(200);
    w.append(&format!("{long}\nshort\n"));
    assert!(
        settle(&mut doc, |d| shows(d, &long)),
        "unwrapped: one 200-char row"
    );

    h.set_wrap(true);
    assert!(
        settle(&mut doc, |d| !shows(d, &long) && shows(d, "short")),
        "got {:?}",
        texts(&doc)
    );
    let t = texts(&doc);
    let xs: Vec<&String> = t.iter().filter(|s| s.chars().all(|c| c == 'x')).collect();
    assert!(xs.len() >= 2, "wrapped into parts: {xs:?}");
    assert_eq!(
        xs.iter().map(|s| s.len()).sum::<usize>(),
        200,
        "no characters lost"
    );
    assert!(shows(&doc, "1") && shows(&doc, "2"));
    assert!(!shows(&doc, "3"), "continuation parts carry no number");
    assert!(h.wrap());
}

#[test]
fn unknown_line_indices_show_a_dash() {
    let opts = MemoryOptions {
        index_delay: Some(Duration::from_secs(60)),
        ..MemoryOptions::default()
    };
    let (mut doc, _h, w) = setup(None, opts);
    w.append(&lines(50));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    assert!(shows(&doc, "\u{2014}"), "got {:?}", texts(&doc));
    assert!(!shows(&doc, "1"));
}

#[test]
fn line_index_arriving_later_replaces_the_dash() {
    let opts = MemoryOptions {
        index_delay: Some(Duration::from_millis(100)),
        ..MemoryOptions::default()
    };
    let (mut doc, _h, w) = setup(None, opts);
    w.append(&lines(50));
    assert!(settle(&mut doc, |d| shows(d, "line 0") && shows(d, "\u{2014}")));
    assert!(
        settle(&mut doc, |d| shows(d, "1") && !shows(d, "\u{2014}")),
        "got {:?}",
        texts(&doc)
    );
}

#[test]
fn runs_carry_tips_cursor_and_click_actions() {
    let decorate: Decorator = Arc::new(|line: &str| {
        let mut runs = Vec::new();
        if let Some(i) = line.find("ERROR") {
            runs.push(LineRun {
                range: i..i + 5,
                style: Some("err".into()),
                tip: Some("an error".into()),
                action: Some(format!("open:{line}").into()),
            });
        }
        runs
    });
    let (mut doc, h, w) = setup(Some(decorate), MemoryOptions::default());
    w.append("ok\nsomething ERROR here\n");
    assert!(settle(&mut doc, |d| shows(d, "ERROR")));
    // the styled run is drawn in its own colour
    let red = doc.display_list().cmds().iter().any(|c| {
        matches!(c, DrawCmd::Text { run, .. } if &*run.text == "ERROR" && run.color == rwg_value::Color::rgb(0xff, 0, 0))
    });
    assert!(red, "run.err colour applied");

    let clicked: Rc<RefCell<Vec<LineAction>>> = Rc::default();
    let c = Rc::clone(&clicked);
    h.on_action(move |_, a| c.borrow_mut().push(a.clone()));

    // find the run by sweeping the second row (y ~ 18) left to right
    let y = 18.0;
    let x = (0..400)
        .map(|x| x as f32)
        .find(|&x| {
            doc.pointer_moved(Point::new(x, y), Modifiers::default(), 0);
            doc.tooltip().is_some()
        })
        .expect("a tip somewhere on the ERROR run");
    assert_eq!(doc.tooltip().unwrap().text, "an error");
    assert_eq!(doc.cursor(), CursorIcon::Pointer, "action runs show a hand");

    doc.pointer_down(
        Point::new(x + 1.0, y),
        MouseButton::Left,
        Modifiers::default(),
    );
    doc.pointer_up(
        Point::new(x + 1.0, y),
        MouseButton::Left,
        Modifiers::default(),
    );
    let mut mm = rwg_engine::CrudeText;
    doc.pump(&mut mm);
    let got = clicked.borrow();
    assert_eq!(got.len(), 1, "one action");
    assert_eq!(&*got[0].action, "open:something ERROR here");
    assert_eq!(got[0].line_index, Some(1));
    assert_eq!(got[0].part, 0);

    // plain text: no tip, default cursor
    doc.pointer_moved(Point::new(x, 6.0), Modifiers::default(), 0);
    assert!(doc.tooltip().is_none());
}

#[test]
fn an_empty_document_settles_quietly_and_shows_lines_once_they_arrive() {
    let (mut doc, _h, w) = setup(None, MemoryOptions::default());
    let mut mm = rwg_engine::CrudeText;
    for _ in 0..20 {
        doc.pump(&mut mm);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!doc.needs_pump(), "no request loop on an empty document");
    w.append("first\n");
    assert!(
        settle(&mut doc, |d| shows(d, "first")),
        "got {:?}",
        texts(&doc)
    );
}

#[test]
fn the_action_callback_gets_the_document_and_its_edits_land_next_frame() {
    let decorate = |line: &str| {
        vec![LineRun {
            range: 0..line.len(),
            action: Some("go".into()),
            ..LineRun::default()
        }]
    };
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(
        "<style>html,body{height:100%} body{margin:0;display:flex;flex-direction:column}          log-view{flex:1;font-size:10px;line-height:12px}</style>         <div class=bar><span id=status>before</span></div><log-view id=log></log-view>",
    );
    let views = rwg_logview::install(&mut doc);
    let node = doc.query("#log").unwrap();
    let (mem, w) = MemoryDocument::new(decorate, MemoryOptions::default());
    let h = views.bind(&mut doc, node, mem);
    let status = doc.query("#status").unwrap();
    h.on_action(move |doc, a| doc.set_inner_html(status, &format!("after {}", a.action)));
    w.append(
        "clickable
",
    );
    assert!(settle(&mut doc, |d| shows(d, "clickable")));
    // a flex-column body: the log view sits below the bar, full width
    let lv = doc.box_of(node).unwrap();
    assert_eq!(lv.w, 400.0);
    let p = Point::new(60.0, lv.y + 6.0);
    doc.pointer_moved(p, Modifiers::default(), 0);
    doc.pointer_down(p, MouseButton::Left, Modifiers::default());
    assert!(
        doc.pointer_up(p, MouseButton::Left, Modifiers::default()),
        "needs a pump"
    );
    let mut mm = rwg_engine::CrudeText;
    doc.pump(&mut mm);
    assert!(shows(&doc, "after go"), "got {:?}", texts(&doc));
}

#[test]
fn user_driven_follow_changes_are_reported() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(300));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    let seen: Rc<RefCell<Vec<bool>>> = Rc::default();
    let s = Rc::clone(&seen);
    h.on_follow_changed(move |_, on| s.borrow_mut().push(on));

    doc.set_focus(Some(h.node()), true);
    doc.key_down(NamedKey::End, Code::End, Modifiers::default(), false);
    assert!(settle(&mut doc, |d| shows(d, "line 299")));
    doc.wheel(Point::new(100.0, 100.0), 0.0, -48.0, Modifiers::default());
    let mut mm = rwg_engine::CrudeText;
    doc.pump(&mut mm);
    assert_eq!(*seen.borrow(), vec![true, false], "End, then scrolling up");

    // programmatic changes are the caller's own business - not reported
    h.set_follow(true);
    assert!(settle(&mut doc, |_| h.is_following()));
    assert_eq!(seen.borrow().len(), 2);
}

#[test]
fn scroll_to_command_reports_follow_changes() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(300));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));

    h.set_follow(true);
    assert!(settle(&mut doc, |_| h.is_following()));

    let seen: Rc<RefCell<Vec<bool>>> = Rc::default();
    let s = Rc::clone(&seen);
    h.on_follow_changed(move |_, on| s.borrow_mut().push(on));

    h.scroll_to(LineAnchor::Index(0));
    assert!(settle(&mut doc, |d| shows(d, "line 0") && !h.is_following()));

    h.scroll_to(LineAnchor::End);
    assert!(settle(&mut doc, |d| shows(d, "line 299") && h.is_following()));

    h.scroll_to(LineAnchor::Index(0));
    assert!(settle(&mut doc, |d| shows(d, "line 0") && !h.is_following()));
    assert_eq!(
        *seen.borrow(),
        vec![false, true, false],
        "scroll_to top, end, top"
    );

    // a no-op scroll_to does not re-report the current state
    h.scroll_to(LineAnchor::Index(0));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    h.scroll_to(LineAnchor::Index(0));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    assert_eq!(seen.borrow().len(), 3, "no-op scroll_to does not notify");
}

// --- coverage round 2026-10-11 (ADR-0074) ------------------------------------

/// A synchronous in-memory document whose text can be swapped wholesale -
/// a file replaced under the view. Answers inside `request` (allowed: the
/// sink just queues the reply for the next frame).
struct Swappable {
    text: Rc<RefCell<Vec<String>>>,
    sink: Rc<RefCell<Option<rwg_logview::DocumentSink>>>,
}

impl Swappable {
    fn offsets(lines: &[String]) -> Vec<u64> {
        let mut at = 0;
        lines
            .iter()
            .map(|l| {
                let o = at;
                at += l.len() as u64 + 1;
                o
            })
            .collect()
    }
    fn info(&self) -> rwg_logview::DocumentInfo {
        let t = self.text.borrow();
        rwg_logview::DocumentInfo {
            size: t.iter().map(|l| l.len() as u64 + 1).sum(),
            line_count: Some(t.len() as u64),
            longest_line: t.iter().map(|l| l.len() as u64).max().unwrap_or(0),
        }
    }
}

impl rwg_logview::TextDocument for Swappable {
    fn attach(&mut self, sink: rwg_logview::DocumentSink) {
        sink.info(self.info());
        *self.sink.borrow_mut() = Some(sink);
    }
    fn set_wrap(&mut self, _columns: Option<u32>) {}
    fn request(&mut self, r: rwg_logview::LinesRequest) {
        use rwg_logview::{Direction, LineAnchor};
        let t = self.text.borrow();
        let offs = Self::offsets(&t);
        let n = t.len();
        let (from, to) = match (r.anchor, r.direction) {
            (LineAnchor::Offset(x), Direction::Forward) => {
                let s = offs.iter().position(|&o| o >= x).unwrap_or(n);
                (s, (s + r.count).min(n))
            }
            (LineAnchor::Offset(x), Direction::Backward) => {
                let e = offs.iter().position(|&o| o >= x).unwrap_or(n);
                (e.saturating_sub(r.count), e)
            }
            (LineAnchor::Index(i), Direction::Forward) => {
                let s = (i as usize).min(n);
                (s, (s + r.count).min(n))
            }
            (LineAnchor::Index(i), Direction::Backward) => {
                let e = (i as usize).min(n);
                (e.saturating_sub(r.count), e)
            }
            (LineAnchor::End, Direction::Backward) => (n.saturating_sub(r.count), n),
            (LineAnchor::End, Direction::Forward) => (n, n),
        };
        let lines = (from..to)
            .map(|i| rwg_logview::DocLine {
                offset: offs[i],
                index: Some(i as u64),
                parts: vec![rwg_logview::LinePart {
                    text: t[i].clone(),
                    runs: vec![],
                }],
            })
            .collect();
        let sink = self.sink.borrow();
        sink.as_ref().unwrap().lines(rwg_logview::LinesReply {
            id: r.id,
            lines,
            reached_start: from == 0,
            reached_end: to == n,
        });
    }
}

/// Shared text + the sink the view gave it, for a [`Swappable`] test.
type SwapState = (
    Rc<RefCell<Vec<String>>>,
    Rc<RefCell<Option<rwg_logview::DocumentSink>>>,
);

fn swappable_setup(first: &str) -> (Document, LogViewHandle, SwapState) {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} log-view{height:200px;font-size:10px;line-height:12px}</style>\
         <log-view id=log></log-view>",
    );
    let views = rwg_logview::install(&mut doc);
    let node = doc.query("#log").unwrap();
    let text = Rc::new(RefCell::new(
        (0..50).map(|i| format!("{first}{i}")).collect::<Vec<_>>(),
    ));
    let sink = Rc::new(RefCell::new(None));
    let handle = views.bind(
        &mut doc,
        node,
        Swappable {
            text: text.clone(),
            sink: sink.clone(),
        },
    );
    (doc, handle, (text, sink))
}

#[test]
fn a_document_reset_drops_the_cache_and_shows_the_new_text() {
    let (mut doc, _h, (text, sink)) = swappable_setup("old");
    assert!(
        settle(&mut doc, |d| shows(d, "old0")),
        "got {:?}",
        texts(&doc)
    );
    // the file is replaced; the document says so
    *text.borrow_mut() = (0..50).map(|i| format!("new{i}")).collect();
    sink.borrow().as_ref().unwrap().reset();
    assert!(
        settle(&mut doc, |d| shows(d, "new0") && !shows(d, "old0")),
        "got {:?}",
        texts(&doc)
    );
    assert!(format!("{:?}", sink.borrow().as_ref().unwrap()).contains("DocumentSink"));
}

#[test]
fn a_view_reset_rereads_what_it_had_cached() {
    let (mut doc, h, (text, _sink)) = swappable_setup("old");
    assert!(settle(&mut doc, |d| shows(d, "old0")));
    // replaced silently: the view keeps showing its cache...
    *text.borrow_mut() = (0..50).map(|i| format!("new{i}")).collect();
    let mut mm = rwg_engine::CrudeText;
    for _ in 0..5 {
        doc.pump(&mut mm);
    }
    assert!(shows(&doc, "old0"), "still the cached lines");
    // ...until the host asks for a reset
    h.reset();
    assert!(
        settle(&mut doc, |d| shows(d, "new0") && !shows(d, "old0")),
        "got {:?}",
        texts(&doc)
    );
}

#[test]
fn line_numbers_can_be_hidden_and_shown_again() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(100));
    assert!(settle(&mut doc, |d| shows(d, "line 0") && shows(d, "1")));
    assert!(h.line_numbers(), "on by default");
    h.set_line_numbers(false);
    assert!(
        settle(&mut doc, |d| !shows(d, "1") && shows(d, "line 0")),
        "got {:?}",
        texts(&doc)
    );
    assert!(!h.line_numbers());
    h.set_line_numbers(true);
    assert!(settle(&mut doc, |d| shows(d, "1")));
}

/// The first "line N" row drawn (the top visible line).
fn top_line(doc: &Document) -> Option<usize> {
    texts(doc)
        .iter()
        .filter_map(|t| t.strip_prefix("line ")?.parse::<usize>().ok())
        .min()
}

fn press_drag_release(doc: &mut Document, from: Point, to: Point) {
    doc.pointer_moved(from, Modifiers::default(), 0);
    doc.pointer_down(from, MouseButton::Left, Modifiers::default());
    doc.pointer_moved(to, Modifiers::default(), 1);
    doc.pointer_up(to, MouseButton::Left, Modifiers::default());
}

#[test]
fn the_vertical_scrollbar_pages_on_a_track_click_and_seeks_on_a_thumb_drag() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(1000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    // the bar sits at the right edge; the thumb starts at the top, so a
    // click near the bottom of the track is below it: one page down
    let track_x = 396.0;
    doc.pointer_moved(Point::new(track_x, 190.0), Modifiers::default(), 0);
    doc.pointer_down(
        Point::new(track_x, 190.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    doc.pointer_up(
        Point::new(track_x, 190.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert!(
        settle(&mut doc, |d| top_line(d)
            .is_some_and(|t| (10..=20).contains(&t))),
        "one page ~ 15 rows; got top {:?}",
        top_line(&doc)
    );
    // back to the top (scroll_to an index), then drag the thumb from the
    // top to the bottom: the end of the document
    h.scroll_to(rwg_logview::LineAnchor::Index(0));
    assert!(settle(&mut doc, |d| top_line(d) == Some(0)));
    press_drag_release(
        &mut doc,
        Point::new(track_x, 3.0),
        Point::new(track_x, 199.0),
    );
    assert!(
        settle(&mut doc, |d| shows(d, "line 999")),
        "thumb dragged to the bottom; got {:?}",
        top_line(&doc)
    );
    assert!(h.is_following(), "at the end: following again");
    press_drag_release(
        &mut doc,
        Point::new(track_x, 197.0),
        Point::new(track_x, 100.0),
    );
    assert!(
        settle(&mut doc, |d| top_line(d)
            .is_some_and(|t| t > 300 && t < 700)),
        "dragged to the middle; got {:?}",
        top_line(&doc)
    );
}

/// A thumb drag whose release the view never saw (the button went up
/// outside the window; the capture was lost) ends: the pointer moving on
/// over the text, its button up, scrolls nothing.
#[test]
fn a_thumb_drag_ends_when_its_release_is_lost() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(1000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    let track_x = 396.0;
    let none = Modifiers::default();
    let press = |doc: &mut Document| {
        doc.pointer_moved(Point::new(track_x, 3.0), none, 0);
        doc.pointer_down(Point::new(track_x, 3.0), MouseButton::Left, none);
        doc.pointer_moved(Point::new(track_x, 199.0), none, 1);
        assert!(settle(doc, |d| shows(d, "line 999")), "dragged to the end");
    };

    // the button is up on the next move: the drag is over
    press(&mut doc);
    doc.pointer_moved(Point::new(100.0, 100.0), none, 0);
    doc.pointer_moved(Point::new(100.0, 20.0), none, 0);
    assert!(settle(&mut doc, |d| shows(d, "line 999")));
    assert!(h.is_following(), "still at the end");
    assert_eq!(doc.pointer_capture_element(), None, "the capture let go");

    // the host took the capture away: the drag is over too
    h.scroll_to(rwg_logview::LineAnchor::Index(0));
    assert!(settle(&mut doc, |d| top_line(d) == Some(0)));
    press(&mut doc);
    let view = doc.pointer_capture_element().expect("the drag captured");
    doc.release_pointer_capture(view);
    doc.pointer_moved(Point::new(100.0, 20.0), none, 1);
    assert!(settle(&mut doc, |d| shows(d, "line 999")));
    assert!(h.is_following());
}

#[test]
fn the_horizontal_scrollbar_pages_and_drags_long_lines() {
    let (mut doc, _h, w) = setup(None, MemoryOptions::default());
    let long: String = (0..30).map(|i| format!("w{i:02}-segment ")).collect();
    w.append(&format!("{long}\n{}", lines(20)));
    assert!(settle(&mut doc, |d| texts(d)
        .iter()
        .any(|t| t.starts_with("w00"))));
    let starts_at = |d: &Document, s: &str| texts(d).iter().any(|t| t.starts_with(s));
    // the h-bar runs along the bottom; its thumb starts at the left, so a
    // click near the right end of the track pages right
    doc.pointer_moved(Point::new(380.0, 196.0), Modifiers::default(), 0);
    doc.pointer_down(
        Point::new(380.0, 196.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    doc.pointer_up(
        Point::new(380.0, 196.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    let mut mm = rwg_engine::CrudeText;
    doc.pump(&mut mm);
    // the text is drawn shifted left: its first glyph run starts off-screen
    let shifted = doc.display_list().cmds().iter().any(|c| {
        matches!(c, DrawCmd::Text { run, origin, .. } if run.text.starts_with("w00") && origin.x < 0.0)
    });
    assert!(shifted, "paged right");
    assert!(starts_at(&doc, "w00"));
    // Shift+wheel scrolls sideways
    let first_x = |d: &Document| {
        d.display_list().cmds().iter().find_map(|c| match c {
            DrawCmd::Text { run, origin, .. } if run.text.starts_with("w00") => Some(origin.x),
            _ => None,
        })
    };
    let before = first_x(&doc).unwrap();
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    doc.wheel(Point::new(100.0, 100.0), 0.0, 48.0, shift);
    doc.pump(&mut mm);
    assert_eq!(first_x(&doc), Some(before - 48.0));
    // the thumb dragged all the way left, then all the way right
    let thumb = |d: &Document| {
        d.display_list()
            .cmds()
            .iter()
            .find_map(|c| match c {
                DrawCmd::FillRoundRect { rect, .. } | DrawCmd::BackgroundRoundRect { rect, .. }
                    if rect.y > 190.0 =>
                {
                    Some(Point::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0))
                }
                _ => None,
            })
            .expect("the h-thumb")
    };
    let from = thumb(&doc);
    press_drag_release(&mut doc, from, Point::new(-50.0, from.y));
    doc.pump(&mut mm);
    assert!(first_x(&doc).is_some_and(|x| x > 0.0), "back at the start");
    let from = thumb(&doc);
    press_drag_release(&mut doc, from, Point::new(500.0, from.y));
    doc.pump(&mut mm);
    let end = long.trim_end().chars().count() as f32 * COL;
    let right = first_x(&doc).unwrap() + end;
    assert!(
        (370.0..=400.0).contains(&right),
        "the line's end in view: {right}"
    );
}

#[test]
fn a_scroll_up_right_after_a_jump_waits_for_the_lines_above() {
    // regression: the lines above line 500 are still being fetched when the
    // wheel arrives; the scroll used to be dropped (top stayed at 500)
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(1000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    h.scroll_to(rwg_logview::LineAnchor::Index(500));
    assert!(
        settle(&mut doc, |d| top_line(d) == Some(500)),
        "got {:?}",
        top_line(&doc)
    );
    assert!(!h.is_following());
    doc.pointer_moved(Point::new(100.0, 100.0), Modifiers::default(), 0);
    doc.wheel(
        Point::new(100.0, 100.0),
        0.0,
        -48.0 * 3.0,
        Modifiers::default(),
    );
    assert!(
        settle(&mut doc, |d| top_line(d) == Some(488)),
        "3 notches = 12 rows up; got {:?}",
        top_line(&doc)
    );
}

#[test]
fn a_scroll_during_a_jump_applies_to_where_the_jump_lands() {
    let opts = MemoryOptions {
        latency: Duration::from_millis(30),
        ..MemoryOptions::default()
    };
    let (mut doc, h, w) = setup(None, opts);
    w.append(&lines(1000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    h.scroll_to(rwg_logview::LineAnchor::Index(500));
    // before the (slow) reply: one notch down = 4 rows
    doc.pointer_moved(Point::new(100.0, 100.0), Modifiers::default(), 0);
    doc.pump(&mut rwg_engine::CrudeText);
    doc.wheel(Point::new(100.0, 100.0), 0.0, 48.0, Modifiers::default());
    assert!(
        settle(&mut doc, |d| top_line(d) == Some(504)),
        "got {:?}",
        top_line(&doc)
    );
    // and a new jump forgets an unpaid scroll
    h.scroll_to(rwg_logview::LineAnchor::Index(100));
    doc.wheel(Point::new(100.0, 100.0), 0.0, -48.0, Modifiers::default());
    h.scroll_to(rwg_logview::LineAnchor::Index(200));
    assert!(
        settle(&mut doc, |d| top_line(d) == Some(200)),
        "got {:?}",
        top_line(&doc)
    );
}

// --- selection & copy (ADR-0082) --------------------------------------------

/// Text-area geometry with CrudeText at 10px: 5.2px columns, 12px rows, the
/// text starting right of a 5-digit gutter (7 columns) and half a column of
/// padding.
const TEXT_X: f32 = 39.0;
const COL: f32 = 5.2;

fn at(col: f32, row: f32) -> Point {
    Point::new(TEXT_X + col * COL, row * 12.0 + 6.0)
}

fn ctrl() -> Modifiers {
    Modifiers {
        ctrl: true,
        ..Default::default()
    }
}

fn clipboard(doc: &mut Document) -> Option<String> {
    doc.with_clipboard(|c| c.text().unwrap())
}

/// Pump until the clipboard holds something (a copy may need replies).
fn settle_clipboard(doc: &mut Document) -> Option<String> {
    let mut mm = rwg_engine::CrudeText;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        doc.pump(&mut mm);
        if let Some(t) = clipboard(doc) {
            return Some(t);
        }
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn line_offset(i: usize) -> u64 {
    (0..i).map(|n| format!("line {n}\n").len() as u64).sum()
}

#[test]
fn a_drag_selects_and_ctrl_c_copies_from_the_cache() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(1000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    doc.set_focus(Some(h.node()), true);

    // "li|ne 1" ... "line| 3"
    press_drag_release(&mut doc, at(2.0, 1.0), at(4.0, 3.0));
    let mut mm = rwg_engine::CrudeText;
    doc.pump(&mut mm);
    assert_eq!(
        h.selection(),
        Some(LogSelection::new(
            LogPosition::new(line_offset(1), 2),
            LogPosition::new(line_offset(3), 4),
        ))
    );
    // highlighted: three rows get a translucent fill
    let fills = doc
        .display_list()
        .cmds()
        .iter()
        .filter(|c| matches!(c, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if color.a > 0 && color.a < 255))
        .count();
    assert_eq!(fills, 3, "one highlight per selected row");

    doc.key_down('c', Code::KeyC, ctrl(), false);
    assert_eq!(
        settle_clipboard(&mut doc).as_deref(),
        Some("ne 1\nline 2\nline")
    );

    // a plain click clears it
    press_drag_release(&mut doc, at(1.0, 5.0), at(1.0, 5.0));
    doc.pump(&mut mm);
    assert_eq!(h.selection(), None);
}

#[test]
fn ctrl_a_ctrl_c_gathers_lines_the_view_never_held() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(20_000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    doc.set_focus(Some(h.node()), true);
    doc.key_down('a', Code::KeyA, ctrl(), false);
    doc.key_down('c', Code::KeyC, ctrl(), false);
    let want = (0..20_000)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let got = settle_clipboard(&mut doc).expect("copied");
    assert_eq!(got.len(), want.len());
    assert!(got == want, "the whole document, in order");
    assert_eq!(h.selection(), Some(LogSelection::all()));
}

#[test]
fn a_copy_over_the_limit_reports_instead_of_copying() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(5000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    h.set_copy_limit(1000);
    let seen: Rc<RefCell<Vec<LogSelection>>> = Rc::default();
    let s = Rc::clone(&seen);
    h.on_copy_too_large(move |_, sel| s.borrow_mut().push(*sel));

    h.select_all();
    h.copy();
    assert!(settle(&mut doc, |_| !seen.borrow().is_empty()));
    assert_eq!(*seen.borrow(), vec![LogSelection::all()]);
    assert_eq!(clipboard(&mut doc), None, "clipboard untouched");
}

#[test]
fn an_on_copy_handler_gets_the_bookmarks_instead() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(100));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    let seen: Rc<RefCell<Vec<LogSelection>>> = Rc::default();
    let s = Rc::clone(&seen);
    h.on_copy(move |_, sel| s.borrow_mut().push(*sel));
    let sel = LogSelection::new(
        LogPosition::new(line_offset(2), 1),
        LogPosition::new(line_offset(50), 3),
    );
    h.set_selection(Some(sel));
    h.copy();
    assert!(settle(&mut doc, |_| !seen.borrow().is_empty()));
    assert_eq!(*seen.borrow(), vec![sel]);
    assert_eq!(clipboard(&mut doc), None);
}

#[test]
fn double_click_selects_a_word_shift_click_extends_escape_clears() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append("alpha beta_2 gamma\nsecond line\n");
    assert!(settle(&mut doc, |d| shows(d, "second line")));
    doc.set_focus(Some(h.node()), true);
    let mut mm = rwg_engine::CrudeText;
    let none = Modifiers::default();

    // double-click inside "beta_2" (columns 6..12)
    for _ in 0..2 {
        doc.pointer_down(at(8.3, 0.0), MouseButton::Left, none);
        doc.pointer_up(at(8.3, 0.0), MouseButton::Left, none);
    }
    doc.pump(&mut mm);
    assert_eq!(
        h.selection(),
        Some(LogSelection::new(
            LogPosition::new(0, 6),
            LogPosition::new(0, 12)
        ))
    );

    // shift-click on the next row extends from the anchor
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    std::thread::sleep(Duration::from_millis(600)); // not a triple click
    doc.pointer_down(at(6.0, 1.0), MouseButton::Left, shift);
    doc.pointer_up(at(6.0, 1.0), MouseButton::Left, shift);
    doc.pump(&mut mm);
    let second = "alpha beta_2 gamma\n".len() as u64;
    assert_eq!(
        h.selection(),
        Some(LogSelection::new(
            LogPosition::new(0, 6),
            LogPosition::new(second, 6)
        ))
    );
    doc.key_down('c', Code::KeyC, ctrl(), false);
    assert_eq!(
        settle_clipboard(&mut doc).as_deref(),
        Some("beta_2 gamma\nsecond")
    );

    doc.key_down(NamedKey::Escape, Code::Escape, none, false);
    doc.pump(&mut mm);
    assert_eq!(h.selection(), None);
}

#[test]
fn dragging_below_the_view_scrolls_and_keeps_extending() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(1000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    let none = Modifiers::default();
    doc.pointer_moved(at(0.0, 1.0), none, 0);
    doc.pointer_down(at(0.0, 1.0), MouseButton::Left, none);
    let mut mm = rwg_engine::CrudeText;
    for _ in 0..10 {
        doc.pointer_moved(Point::new(100.0, 260.0), none, 1);
        doc.pump(&mut mm);
    }
    doc.pointer_up(Point::new(100.0, 260.0), MouseButton::Left, none);
    doc.pump(&mut mm);
    assert!(top_line(&doc).unwrap() > 10, "scrolled while dragging");
    let sel = h.selection().expect("selected");
    assert_eq!(sel.start, LogPosition::new(line_offset(1), 0));
    assert!(sel.end.line_offset > line_offset(20), "{sel:?}");
}

#[test]
fn triple_click_selects_the_line_and_a_mid_document_copy_stops_at_its_end() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(20_000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    doc.set_focus(Some(h.node()), true);
    let none = Modifiers::default();
    let mut mm = rwg_engine::CrudeText;
    for _ in 0..3 {
        doc.pointer_down(at(2.0, 2.0), MouseButton::Left, none);
        doc.pointer_up(at(2.0, 2.0), MouseButton::Left, none);
    }
    doc.pump(&mut mm);
    assert_eq!(
        h.selection(),
        Some(LogSelection::new(
            LogPosition::new(line_offset(2), 0),
            LogPosition::new(line_offset(2), "line 2".len() as u32),
        ))
    );

    // far from the cache: gathered by requests, which stop at the
    // selection's end instead of running to the document's
    h.set_selection(Some(LogSelection::new(
        LogPosition::new(line_offset(15_000), 5),
        LogPosition::new(line_offset(15_002), 4),
    )));
    h.copy();
    assert_eq!(
        settle_clipboard(&mut doc).as_deref(),
        Some("15000\nline 15001\nline")
    );
}

#[test]
fn a_cached_copy_over_the_limit_without_a_handler_is_diagnosed() {
    use rwg_diagnostics::{Diagnostic, DiagnosticSink};
    use std::sync::Mutex;
    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<Diagnostic>>>);
    impl DiagnosticSink for Sink {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    let sink = Sink::default();
    doc.diagnostics().set_sink(sink.clone());
    w.append(&lines(100));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    h.set_copy_limit(10);
    h.set_selection(Some(LogSelection::new(
        LogPosition::new(0, 0),
        LogPosition::new(line_offset(3), 0),
    )));
    h.copy();
    assert!(settle(&mut doc, |_| !sink.0.lock().unwrap().is_empty()));
    assert!(
        sink.0
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.target == "logview.copy"),
        "{:?}",
        sink.0.lock().unwrap()
    );
    assert_eq!(clipboard(&mut doc), None);
}

#[test]
fn dragging_above_the_view_scrolls_up() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(1000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    h.scroll_to(rwg_logview::LineAnchor::Index(500));
    assert!(settle(&mut doc, |d| top_line(d) == Some(500)));
    let none = Modifiers::default();
    let mut mm = rwg_engine::CrudeText;
    doc.pointer_moved(at(0.0, 5.0), none, 0);
    doc.pointer_down(at(0.0, 5.0), MouseButton::Left, none);
    for _ in 0..5 {
        doc.pointer_moved(Point::new(100.0, -40.0), none, 1);
        doc.pump(&mut mm);
    }
    doc.pointer_up(Point::new(100.0, -40.0), MouseButton::Left, none);
    doc.pump(&mut mm);
    // the lines above come from the document's worker: under load they
    // land a few pumps later
    assert!(
        settle(&mut doc, |d| top_line(d).is_some_and(|t| t < 500)),
        "scrolled up"
    );
    let sel = h.selection().expect("selected");
    assert_eq!(sel.end, LogPosition::new(line_offset(505), 0));
    assert!(sel.start.line_offset < line_offset(500), "{sel:?}");
}

#[test]
fn scrolling_far_drops_distant_lines_and_rereads_them_on_the_way_back() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    w.append(&lines(2000));
    assert!(settle(&mut doc, |d| shows(d, "line 0")));
    let p = Point::new(100.0, 100.0);
    doc.pointer_moved(p, Modifiers::default(), 0);
    // 40 rows at a time, far past what the view keeps cached
    for i in 1..=12 {
        doc.wheel(p, 0.0, 480.0, Modifiers::default());
        assert!(
            settle(&mut doc, |d| top_line(d) == Some(i * 40)),
            "step {i}: {:?}",
            top_line(&doc)
        );
    }
    for i in (0..12).rev() {
        doc.wheel(p, 0.0, -480.0, Modifiers::default());
        assert!(
            settle(&mut doc, |d| top_line(d) == Some(i * 40)),
            "back {i}: {:?}",
            top_line(&doc)
        );
    }
    // Home from the middle: the top
    h.scroll_to(rwg_logview::LineAnchor::Index(700));
    assert!(settle(&mut doc, |d| top_line(d) == Some(700)));
    doc.set_focus(Some(h.node()), true);
    doc.key_down(NamedKey::Home, Code::Home, Modifiers::default(), false);
    assert!(settle(&mut doc, |d| top_line(d) == Some(0)));
    assert!(!h.is_following());
}

#[test]
fn a_double_click_selects_a_word_of_a_wrapped_line_or_one_other_character() {
    let (mut doc, h, w) = setup(None, MemoryOptions::default());
    let long: String = (0..40).map(|i| format!("w{i:03} ")).collect();
    w.append(&format!("{long}\nab, cd\n"));
    h.set_wrap(true);
    assert!(settle(&mut doc, |d| shows(d, "ab, cd")
        && texts(d).iter().all(|t| t.len() < 100)));
    doc.set_focus(Some(h.node()), true);
    let none = Modifiers::default();
    let dbl = |doc: &mut Document, p: Point| {
        std::thread::sleep(Duration::from_millis(600)); // not a third click
        for _ in 0..2 {
            doc.pointer_down(p, MouseButton::Left, none);
            doc.pointer_up(p, MouseButton::Left, none);
        }
        doc.pump(&mut rwg_engine::CrudeText);
    };
    let copied = |doc: &mut Document| {
        doc.key_down('c', Code::KeyC, ctrl(), false);
        settle_clipboard(doc)
    };
    // a word in the wrapped line's second row (where the row breaks
    // depends on whether the scrollbar took its width yet: try a few
    // columns)
    let is_word =
        |w: &str| w.len() == 4 && w.starts_with('w') && w[1..].chars().all(|c| c.is_ascii_digit());
    let word = (1..5)
        .find_map(|c| {
            dbl(&mut doc, at(c as f32, 1.0));
            copied(&mut doc).filter(|w| is_word(w))
        })
        .expect("a word in the second row");
    assert!(
        word[1..].parse::<usize>().unwrap() > 0,
        "not the first row's"
    );
    // the comma alone, on the row "ab, cd" is drawn in
    let row = (1..10)
        .find(|&r| {
            dbl(&mut doc, at(2.0, r as f32));
            copied(&mut doc).as_deref() == Some(",")
        })
        .expect("a row where column 2 is the comma");
    // past the end of that line: an empty selection
    dbl(&mut doc, at(30.0, row as f32));
    assert!(
        h.selection().is_none_or(|s| s.is_empty()),
        "{:?}",
        h.selection()
    );
}

#[test]
fn run_backgrounds_the_gutter_border_and_overlapping_runs() {
    let decorate: Decorator = Arc::new(|line: &str| {
        if !line.starts_with("hello") {
            return Vec::new();
        }
        let run = |r: std::ops::Range<usize>, c: &str| LineRun {
            range: r,
            style: Some(c.into()),
            ..LineRun::default()
        };
        // the second overlaps the first: skipped; the third still applies
        vec![run(0..5, "hl"), run(3..8, "err"), run(6..11, "hl")]
    });
    let (mut doc, _h, w) = setup_css(
        "log-view run.hl{background-color:#00ff00} \
         log-view gutter{background-color:#eeeeee;border-right:2px solid #0000ff}",
        Some(decorate),
        MemoryOptions::default(),
    );
    w.append("hello there world\n");
    assert!(settle(&mut doc, |d| shows(d, "hello")));
    let fills: Vec<(rwg_geom::Rect, rwg_value::Color)> =
        doc.display_list()
            .cmds()
            .iter()
            .filter_map(|c| match c {
                DrawCmd::FillRect { rect, color, .. }
                | DrawCmd::BackgroundRect { rect, color, .. } => Some((*rect, *color)),
                _ => None,
            })
            .collect();
    let col = |x: f32| ((x - TEXT_X) / COL).round() as i32;
    let green: Vec<_> = fills
        .iter()
        .filter(|(_, c)| *c == rwg_value::Color::rgb(0, 0xff, 0))
        .map(|(r, _)| col(r.x)..col(r.right()))
        .collect();
    assert_eq!(green, [0..5, 6..11], "{fills:?}");
    let red = doc.display_list().cmds().iter().any(|c| {
        matches!(c, DrawCmd::Text { run, .. } if run.color == rwg_value::Color::rgb(0xff, 0, 0))
    });
    assert!(!red, "the overlapping run is skipped");
    let blue = fills
        .iter()
        .find(|(_, c)| *c == rwg_value::Color::rgb(0, 0, 0xff))
        .expect("the gutter's border");
    assert_eq!(blue.0.w, 2.0);
    assert!(
        fills
            .iter()
            .any(|(_, c)| *c == rwg_value::Color::rgb(0xee, 0xee, 0xee))
    );
}
