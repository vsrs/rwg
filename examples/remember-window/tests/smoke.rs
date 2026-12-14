//! The example's logic headless: the file round-trips, and the page asks
//! for the saved size - or for `fit-content` with no file.

use remember_window::{PAGE, Remember, SavedSize, WindowConfig};
use rwg::{Document, Size};

fn page_asks(saved: Option<Size>) -> rwg::ContentSize {
    let mut doc = Document::new();
    doc.register_css_function("saved", SavedSize(saved))
        .unwrap();
    doc.load_html(PAGE);
    doc.content_size(&mut rwg::CrudeText, Size::new(1600.0, 1000.0))
}

#[test]
fn the_file_round_trips() {
    let path = std::env::temp_dir()
        .join(format!("rwg-remember-{}", std::process::id()))
        .join("window.txt");
    assert_eq!(WindowConfig::load(&path), None);
    let s = WindowConfig {
        position: (-40, 120),
        size: Size::new(640.0, 480.0),
        maximized: false,
    };
    s.save(&path).unwrap();
    assert_eq!(WindowConfig::load(&path), Some(s));
    let max = WindowConfig {
        maximized: true,
        ..s
    };
    max.save(&path).unwrap();
    assert_eq!(WindowConfig::load(&path), Some(max));
    // a file from before the fifth field
    std::fs::write(&path, "-40 120 640 480").unwrap();
    assert_eq!(WindowConfig::load(&path), Some(s));
    std::fs::write(&path, "not numbers").unwrap();
    assert_eq!(WindowConfig::load(&path), None);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// `saved()` answers both axes; `saved(width)` / `saved(height)` one each.
#[test]
fn saved_answers_both_axes_or_one() {
    let size_of = |css: &str| {
        let mut doc = Document::new();
        doc.register_css_function("saved", SavedSize(Some(Size::new(300.0, 200.0))))
            .unwrap();
        doc.load_html(&format!("<style>html {{ {css} }}</style>"));
        doc.content_size(&mut rwg::CrudeText, Size::new(1600.0, 1000.0))
    };
    for css in [
        "size: saved()",
        "size: saved(width) saved(height)",
        "width: saved(width); height: saved(height)",
    ] {
        let asked = size_of(css);
        assert_eq!(
            (asked.width, asked.height),
            (Some(300.0), Some(200.0)),
            "{css}"
        );
    }
    // a pair means nothing to `width` alone
    assert_eq!(size_of("width: saved()").width, None);
}

#[test]
fn the_page_asks_for_the_saved_size_or_fits() {
    // saved: exactly that
    let asked = page_asks(Some(Size::new(640.0, 480.0)));
    assert_eq!((asked.width, asked.height), (Some(640.0), Some(480.0)));
    // nothing saved: fit-content, at least the page's min-width
    let asked = page_asks(None);
    let (w, h) = (asked.width.unwrap(), asked.height.unwrap());
    assert!((380.0..1600.0).contains(&w), "{w}");
    assert!(h > 50.0 && h < 1000.0, "{h}");
}

/// `remembered(path)` gives the window its own `saved()`: the file's size,
/// or `fit-content` with no file. (Its position and maximized state are
/// the platform's to apply; its close hook saves through the platform's
/// `placement`.)
#[test]
fn a_remembered_window_asks_for_its_saved_size() {
    let dir = std::env::temp_dir().join(format!("rwg-remembered-{}", std::process::id()));
    let path = dir.join("window.txt");
    let asked = |path: &std::path::Path| {
        let w = rwg::Window::builder().html(PAGE).remembered(path).open();
        let asked = w
            .with_document(|d| d.content_size(&mut rwg::CrudeText, Size::new(1600.0, 1000.0)))
            .unwrap();
        w.close();
        asked
    };
    // no file: the page fits
    let fits = asked(&path);
    assert!(fits.width.is_some_and(|w| (380.0..1600.0).contains(&w)));
    // a file: its size
    WindowConfig {
        position: (10, 20),
        size: Size::new(500.0, 300.0),
        maximized: false,
    }
    .save(&path)
    .unwrap();
    let saved = asked(&path);
    assert_eq!((saved.width, saved.height), (Some(500.0), Some(300.0)));
    let _ = std::fs::remove_dir_all(dir);
}
