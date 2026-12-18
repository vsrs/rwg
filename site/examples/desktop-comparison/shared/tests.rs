use crate::{app, controller};
use rwg::{
    Document, Size,
    events::{Code, Modifiers, MouseButton, NamedKey},
};
use std::sync::{Arc, Mutex};

const READY: &str = "COMPARISON_STATE filter_len=0 matches=100 selected=project-001 snapshot=0 editor_focused=0 first_visible=project-001";

fn unpumped_document() -> Document {
    let mut d = Document::new();
    d.set_viewport(Size::new(app::WIDTH, app::HEIGHT));
    d.load_html(&app::page());
    controller::bind(&mut d);
    d
}

fn document() -> Document {
    let mut d = unpumped_document();
    settle(&mut d);
    d
}

fn settle(d: &mut Document) {
    for _ in 0..4 {
        d.pump(&mut rwg::CrudeText);
    }
}

fn click(d: &mut Document, id: &str) {
    let p = d.viewport_rect_of(d.query(id).unwrap()).unwrap().center();
    d.pointer_moved(p, Modifiers::default(), 0);
    d.pointer_down(p, MouseButton::Left, Modifiers::default());
    d.pointer_up(p, MouseButton::Left, Modifiers::default());
    settle(d);
}

#[test]
fn diagnostics_and_initial_geometry() {
    #[derive(Default)]
    struct Sink(Mutex<Vec<rwg::Diagnostic>>);
    impl rwg::DiagnosticSink for Sink {
        fn emit(&self, d: &rwg::Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }
    let sink = Arc::new(Sink::default());
    rwg::set_diagnostics(sink.clone());
    let d = document();
    let messages = sink.0.lock().unwrap();
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(app::state(&d), READY);
    let rect = |s| d.viewport_rect_of(d.query(s).unwrap()).unwrap();
    assert_eq!(rect("nav").w, 200.);
    assert_eq!(rect("aside").w, 250.);
    assert_eq!(rect("#filter").w, 240.);
    assert_eq!(rect("#p1").h, 38.);
    assert_eq!(d.query_all("#yards button").len(), 11);
}

#[test]
fn navigation_preserves_selection_and_refresh_advances_snapshot() {
    let mut d = document();
    click(&mut d, "#y4");
    assert!(app::state(&d).contains("matches=10 selected=project-031"));
    click(&mut d, "#p34");
    click(&mut d, "#y0");
    click(&mut d, "#refresh");
    assert_eq!(
        app::state(&d),
        READY.replace(
            "selected=project-001 snapshot=0",
            "selected=project-034 snapshot=1"
        )
    );
    assert_eq!(d.dom().text_content(d.query("#yard").unwrap()), "yard-04");
    assert_eq!(d.query_all("#projects [aria-pressed=true]").len(), 1);
}

#[test]
fn shortcut_filter_unicode_and_restore() {
    let mut d = document();
    let focus = |d: &mut Document| {
        d.key_down(
            'f',
            Code::KeyF,
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
            false,
        );
        settle(d);
    };
    focus(&mut d);
    assert_eq!(app::state(&d), READY.replace("focused=0", "focused=1"));
    d.text_input("07");
    settle(&mut d);
    assert_eq!(
        app::state(&d),
        "COMPARISON_STATE filter_len=2 matches=11 selected=project-001 snapshot=0 editor_focused=1 first_visible=project-007"
    );
    focus(&mut d);
    d.text_input("\u{410}\u{1f600}");
    settle(&mut d);
    assert_eq!(
        app::state(&d),
        "COMPARISON_STATE filter_len=2 matches=0 selected=project-001 snapshot=0 editor_focused=1 first_visible=none"
    );
    focus(&mut d);
    d.key_down(
        NamedKey::Backspace,
        Code::Backspace,
        Modifiers::default(),
        false,
    );
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    settle(&mut d);
    assert_eq!(app::state(&d), READY);
}

#[test]
fn copy_and_paste_unicode_through_an_isolated_clipboard() {
    use rwg::clipboard::{Clipboard, ClipboardError, MemoryClipboard};
    use std::{cell::RefCell, rc::Rc};

    struct TestClipboard(Rc<RefCell<MemoryClipboard>>);
    impl Clipboard for TestClipboard {
        fn text(&mut self) -> Result<Option<String>, ClipboardError> {
            self.0.borrow_mut().text()
        }
        fn set_text(&mut self, value: &str) -> Result<(), ClipboardError> {
            self.0.borrow_mut().set_text(value)
        }
    }

    let clipboard = Rc::new(RefCell::new(MemoryClipboard::default()));
    rwg::set_clipboard(TestClipboard(clipboard.clone()));
    let mut d = document();
    let payload = "yard-01 / \u{416}\u{6771}\u{1f600}";
    clipboard.borrow_mut().set_text(payload).unwrap();
    let mut shortcut = |letter: char, code: Code| {
        d.key_down(
            letter,
            code,
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
            false,
        );
        settle(&mut d);
    };
    shortcut('f', Code::KeyF);
    shortcut('v', Code::KeyV);
    clipboard.borrow_mut().set_text("sentinel").unwrap();
    shortcut('a', Code::KeyA);
    shortcut('c', Code::KeyC);
    assert_eq!(
        clipboard.borrow_mut().text().unwrap().as_deref(),
        Some(payload)
    );
    assert!(app::state(&d).ends_with("editor_focused=1 first_visible=none"));
}

#[test]
fn every_project_is_selectable_and_filtering_keeps_the_details() {
    let mut d = document();
    for yard in 1..=10 {
        click(&mut d, &format!("#y{yard}"));
        let first = yard * 10 - 9;
        assert!(
            app::state(&d)
                .contains(&format!("matches=10 selected=project-{first:03}"))
        );
        for n in first..first + 10 {
            click(&mut d, &format!("#p{n}"));
            assert_eq!(
                d.dom().text_content(d.query("#name").unwrap()),
                format!("project-{n:03}")
            );
            assert_eq!(
                d.dom().text_content(d.query("#yard").unwrap()),
                format!("yard-{yard:02}")
            );
        }
    }
    click(&mut d, "#filter");
    d.text_input("099");
    settle(&mut d);
    assert!(app::state(&d).contains("matches=1 selected=project-100"));
    assert!(app::state(&d).ends_with("first_visible=project-099"));
    click(&mut d, "#refresh");
    click(&mut d, "#refresh");
    assert!(
        app::state(&d).contains("matches=1 selected=project-100 snapshot=2")
    );
}

#[test]
fn first_partially_visible_row_and_yard_reset() {
    let mut d = document();
    d.scroll_to(d.query("#projects").unwrap(), 0., 45., false);
    settle(&mut d);
    assert!(app::state(&d).ends_with("first_visible=project-002"));
    click(&mut d, "#y8");
    assert!(app::state(&d).ends_with("first_visible=project-071"));
}

#[cfg(windows)]
fn rendered_document(dark: bool) -> (Document, rwg::win::Snapshot) {
    // The first layout caches text metrics. A clean pump with DirectWrite
    // would keep the approximate widths and baselines from CrudeText.
    let mut d = unpumped_document();
    d.set_dark_mode(dark);
    let mut text = rwg_text::default_engine();
    for _ in 0..4 {
        d.pump(text.as_mut());
    }
    let shot =
        rwg::win::snapshot(&d, Size::new(app::WIDTH, app::HEIGHT), 1.).unwrap();
    (d, shot)
}

#[cfg(windows)]
#[test]
fn refresh_label_is_vertically_centered() {
    for dark in [false, true] {
        let (d, shot) = rendered_document(dark);
        let rect = d.viewport_rect_of(d.query("#refresh").unwrap()).unwrap();
        let button = shot.crop(rect, 1.);
        let stride = button.width as usize * 4;
        // Skip the rounded corners. In both themes the label contrasts
        // strongly with the solid fill in the red channel.
        let inset = 8 * 4;
        let fill = button.rgba[inset];
        let ink = |row: &[u8]| {
            row[inset..stride - inset]
                .iter()
                .step_by(4)
                .any(|red| red.abs_diff(fill) > 96)
        };
        let rows = button.rgba.chunks_exact(stride);
        let top = rows.clone().position(ink).expect("missing Refresh label");
        let below = rows.rev().position(ink).unwrap();
        assert!(
            top.abs_diff(below) <= 3,
            "Refresh (dark={dark}): {top}px above, {below}px below"
        );
    }
}

#[cfg(windows)]
#[test]
#[ignore = "writes PNG snapshots"]
fn render_snapshot() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../target/shots");
    std::fs::create_dir_all(&dir).unwrap();
    for (dark, theme) in [(false, "light"), (true, "dark")] {
        let (_, shot) = rendered_document(dark);
        image::save_buffer(
            dir.join(format!("{}-{theme}.png", env!("CARGO_PKG_NAME"))),
            &shot.rgba,
            shot.width,
            shot.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}
