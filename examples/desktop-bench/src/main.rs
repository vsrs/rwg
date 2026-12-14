//! A windowed inventory client and a repeatable input-to-display-list probe.
mod memory;
#[cfg(not(feature = "script"))]
mod native;

use rwg::{
    Document, Point, Size,
    events::{Modifiers, MouseButton},
};
use std::time::{Duration, Instant};
const PAGE: &str = include_str!("page.html");
const WIDTH: f32 = 1280.;
const HEIGHT: f32 = 800.;
const DRIVER: &str = if cfg!(feature = "script") {
    "js"
} else {
    "rust"
};
const A11Y: bool = cfg!(feature = "a11y");

fn fail(message: impl Into<String>) -> ! {
    rwg::diagnostics().emit(rwg::Diagnostic::new(
        rwg::DiagnosticLevel::Error,
        "bench.desktop",
        message,
    ));
    std::process::exit(1)
}

fn bind(doc: &mut Document) {
    #[cfg(not(feature = "script"))]
    native::bind(doc);
    #[cfg(feature = "script")]
    if let Err(e) = doc.eval_script(include_str!("source.js")) {
        fail(e.to_string());
    }
}

fn memory(label: &str) {
    println!(
        r#"{{"driver":"{DRIVER}","a11y":{A11Y},"stage":"{label}"{}}}"#,
        memory::fields()
    );
}

fn window(close: bool) {
    rwg::Window::builder()
        .title("Atlas - Desktop benchmark")
        .size(WIDTH, HEIGHT)
        .html(PAGE)
        .on_ready(move |w, d| {
            bind(d);
            let ready = std::rc::Rc::new(std::cell::Cell::new(false));
            let sample = ready.clone();
            d.on_frame_rendered(move |_| {
                if sample.replace(false) {
                    memory("window");
                    if close {
                        w.close();
                    }
                }
            });
            let mut ticks = 0;
            d.animate(move |doc, _| {
                ticks += 1;
                if ticks > 120 {
                    fail("desktop did not finish loading");
                }
                if ticks >= 8
                    && !doc.query_all("tbody tr[row-key]").is_empty()
                    && doc.query("#tree li").is_some()
                {
                    ready.set(true);
                    // Force a final draw after both sources have populated their windows.
                    doc.set_text(
                        doc.query("footer").unwrap(),
                        "100,000 locations   /   1,000,000 items   /   Ready",
                    );
                    return false;
                }
                true
            });
        })
        .open();
    if let Err(e) = rwg::run() {
        fail(format!("{e:?}"));
    }
}

#[derive(Default, Clone, Copy)]
struct Sample {
    total: Duration,
    restyle: Duration,
    layout: Duration,
    paint: Duration,
    accessibility: Duration,
}

struct Desktop {
    doc: Document,
    text: Box<dyn rwg::layout::TextMeasure>,
    #[cfg(feature = "a11y")]
    sent: Option<rwg::AccessibilitySent>,
}

impl Desktop {
    fn new(text: Box<dyn rwg::layout::TextMeasure>) -> Self {
        let mut doc = Document::new();
        doc.set_window_views(true);
        doc.set_viewport(Size::new(WIDTH, HEIGHT));
        doc.load_html(PAGE);
        bind(&mut doc);
        Self {
            doc,
            text,
            #[cfg(feature = "a11y")]
            sent: None,
        }
    }

    fn settle(&mut self, start: Instant) -> Sample {
        let mut sample = Sample::default();
        for _ in 0..48 {
            let stats = self.doc.pump_timed(self.text.as_mut());
            sample.restyle += stats.restyle;
            sample.layout += stats.layout;
            sample.paint += stats.paint;
            #[cfg(feature = "a11y")]
            {
                let t = Instant::now();
                let update = if let Some(sent) = &mut self.sent {
                    self.doc.accessibility_update(1., sent)
                } else {
                    self.doc
                        .accessibility_initial(None, 1., self.sent.insert(Default::default()))
                };
                std::hint::black_box(update);
                sample.accessibility += t.elapsed();
            }
            if !self.doc.needs_pump() {
                sample.total = start.elapsed();
                return sample;
            }
        }
        fail("desktop did not settle");
    }

    fn report(&self, metric: &str, samples: &mut [Sample]) {
        let n = samples.len();
        let mut median = |f: fn(&Sample) -> Duration| {
            samples.sort_unstable_by_key(f);
            f(&samples[(n - 1) / 2]).as_nanos()
        };
        let restyle = median(|s| s.restyle);
        let layout = median(|s| s.layout);
        let paint = median(|s| s.paint);
        let ax = median(|s| s.accessibility);
        let p50 = median(|s| s.total);
        let p95 = samples[(95 * n).div_ceil(100) - 1].total.as_nanos();
        let elements = self.doc.query_all("*").len();
        let relayouts = samples.iter().filter(|s| !s.layout.is_zero()).count();
        let rows = self.doc.query_all("tbody tr[row-key]").len();
        let files = self.doc.query_all("#tree li").len();
        if !(1..128).contains(&rows) || !(1..1024).contains(&files) {
            fail("invalid realized window");
        }
        #[cfg(feature = "script")]
        let js = format!(r#","quickjs_bytes":{}"#, self.doc.script_heap_bytes());
        #[cfg(not(feature = "script"))]
        let js = "";
        println!(
            r#"{{"driver":"{DRIVER}","a11y":{A11Y},"metric":"{metric}","samples":{n},"samples_with_layout":{relayouts},"elements":{elements},"rows":{rows},"files":{files},"p50_ns":{p50},"p95_ns":{p95},"restyle_ns":{restyle},"layout_ns":{layout},"paint_ns":{paint},"a11y_ns":{ax}{js}{}}}"#,
            memory::fields()
        );
    }

    fn measure(
        &mut self,
        metric: &str,
        count: usize,
        mut action: impl FnMut(&mut Document, usize),
    ) {
        let mut samples = Vec::with_capacity(count);
        for i in 0..count {
            let start = Instant::now();
            action(&mut self.doc, i);
            samples.push(self.settle(start));
        }
        self.report(metric, &mut samples);
    }
}

fn center(doc: &Document, selector: &str) -> Point {
    doc.viewport_rect_of(doc.query(selector).unwrap())
        .unwrap()
        .center()
}
fn click(doc: &mut Document, p: Point) {
    doc.pointer_moved(p, Modifiers::default(), 0);
    doc.pointer_down(p, MouseButton::Left, Modifiers::default());
    doc.pointer_up(p, MouseButton::Left, Modifiers::default());
}

fn run(n: usize) {
    let text = rwg_text::default_engine_with_diagnostics(&rwg::diagnostics());
    let start = Instant::now();
    let mut app = Desktop::new(text);
    let load = app.settle(start);
    app.report("startup", &mut [load]);
    app.measure("resize", n, |d, i| {
        d.set_viewport(Size::new(WIDTH - 8. * (1 + i % 10) as f32, HEIGHT));
    });
    let divider = center(&app.doc, "#divider");
    app.doc
        .pointer_down(divider, MouseButton::Left, Modifiers::default());
    app.measure("splitter", n, |d, i| {
        d.pointer_moved(
            Point::new(divider.x + 4. * (1 + i % 10) as f32, divider.y),
            Modifiers::default(),
            1,
        );
    });
    let end = center(&app.doc, "#divider");
    if end.x == divider.x {
        fail("splitter did not move");
    }
    app.doc
        .pointer_up(end, MouseButton::Left, Modifiers::default());
    app.settle(Instant::now());
    let tabs = [center(&app.doc, "#log"), center(&app.doc, "#notes")];
    app.measure("tabs", n, |d, i| click(d, tabs[i % 2]));
    if app.doc.query("#workspace.notes").is_none() {
        fail("tab sequence did not return to notes");
    }
    let refresh = center(&app.doc, "#refresh");
    let first = app.doc.query("tbody tr[row-key]").unwrap();
    app.measure("refresh", n, |d, _| click(d, refresh));
    if app.doc.query("tbody tr[row-key]") != Some(first) {
        fail("refresh replaced the first keyed row");
    }
    let rev = app.doc.query("tbody tr[row-key] td:last-child").unwrap();
    if app.doc.dom().text_content(rev) != (n + 1).to_string() {
        fail("source revision did not advance");
    }
    for (name, selector) in [("tree_scroll", "#tree"), ("table_scroll", "#port")] {
        let p = center(&app.doc, selector);
        let id = app.doc.query(selector).unwrap();
        app.measure(name, n, |d, _| {
            d.wheel(p, 0., 72., Modifiers::default());
        });
        if app.doc.scroll_offset(id).y <= 0. {
            fail(format!("{name} did not scroll"));
        }
    }

    let port = app.doc.query("#port").unwrap();
    let g = app.doc.scrollbar_geom(port).unwrap();
    let part = rwg::host::ScrollbarPart {
        node: port,
        axis: rwg::host::SbAxis::Y,
        on_thumb: true,
        thumb_start: g.v_thumb.y,
    };
    let top = app.doc.scroll_offset(port).y;
    app.doc.set_animation_time(0.);
    app.measure("thumb_move", n, |d, i| {
        d.set_animation_time(8. * i as f64);
        d.scrollbar_drag_to(
            part,
            g.v_thumb.y + g.v_track.h * 0.5 * (i + 1) as f32 / n as f32,
        );
    });
    if app.doc.scroll_offset(port).y != top
        || app.doc.scrollbar_geom(port).unwrap().v_thumb.y <= g.v_thumb.y
    {
        fail("thumb did not preview independently");
    }
    app.measure("thumb_release", 1, |d, _| {
        d.scrollbar_drag_end();
    });
    if app.doc.scroll_offset(port).y <= top || app.doc.query("tbody tr[row-key='1']").is_some() {
        fail("thumb did not seek on release");
    }

    let select = center(&app.doc, "aside select");
    let mut opens = Vec::new();
    let mut closes = Vec::new();
    for _ in 0..n {
        let start = Instant::now();
        click(&mut app.doc, select);
        let mut sample = app.settle(start);
        let Some((root, serial)) = app
            .doc
            .take_view_requests()
            .into_iter()
            .find_map(|r| match r {
                rwg::ViewRequest::Picker { root, serial, .. } => Some((root, serial)),
                _ => None,
            })
        else {
            fail("All teams picker did not open")
        };
        let size = app
            .doc
            .view_content_size(app.text.as_mut(), root, Size::new(WIDTH, HEIGHT));
        app.doc.set_view_surface_size(root, size);
        let sized = app.settle(start);
        sample.total = sized.total;
        sample.restyle += sized.restyle;
        sample.layout += sized.layout;
        sample.paint += sized.paint;
        sample.accessibility += sized.accessibility;
        if app.doc.view_display_list(root).is_none() {
            fail("picker was not painted");
        }
        opens.push(sample);
        let start = Instant::now();
        app.doc.close_select_picker();
        app.doc.popup_closed(root, serial);
        closes.push(app.settle(start));
        app.doc.take_view_requests();
    }
    app.report("picker_open", &mut opens);
    app.report("picker_close", &mut closes);
}

fn main() {
    memory("process");
    match std::env::args().nth(1).as_deref() {
        Some("--window") => window(false),
        Some("--sample-window") => window(true),
        None => run(30),
        _ => fail("usage: desktop [--window|--sample-window]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    #[ignore = "writes a native snapshot for visual checks"]
    fn render_snapshot() {
        let mut app = Desktop::new(rwg_text::default_engine());
        app.settle(Instant::now());
        let shot = rwg::win::snapshot(&app.doc, Size::new(WIDTH, HEIGHT), 1.0).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
        std::fs::create_dir_all(&dir).unwrap();
        image::save_buffer(
            dir.join("desktop.png"),
            &shot.rgba,
            shot.width,
            shot.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }

    #[test]
    fn workloads_change_the_visible_document() {
        let mut app = Desktop::new(Box::new(rwg::CrudeText));
        app.settle(Instant::now());
        let d = &app.doc;
        assert_eq!(d.query_all("thead th").len(), 10);
        let tab = center(d, "#log");
        click(&mut app.doc, tab);
        app.settle(Instant::now());
        assert!(app.doc.query("#workspace.log").is_some());
        let refresh = center(&app.doc, "#refresh");
        click(&mut app.doc, refresh);
        app.settle(Instant::now());
        let cell = app.doc.query("tbody tr[row-key] td:last-child").unwrap();
        assert_eq!(app.doc.dom().text_content(cell), "2");
        run(2);
    }
}
