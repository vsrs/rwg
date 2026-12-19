//! Perf snapshot for the reconcile pipeline. Human table by default; one JSON
//! object per line with `--json` (consumed by `cargo run -p xtask -- bench`,
//! which appends it to `target/perf-history.jsonl` with git metadata).
//!
//!   cargo run -p rwg-bench --release             # 1k and 10k nodes, table
//!   cargo run -p rwg-bench --release -- --json    # machine-readable
//!   cargo run -p rwg-bench --release -- 5000      # custom node count(s)
//!   cargo run -p rwg-bench --release -- --splice-only --json
//!   cargo run -p rwg-bench --release -- --inner-only --json
//!   cargo run -p rwg-bench --release -- --load-only 1000 10000 100000 --json
//!
//! Metrics per scenario: median restyle / layout / paint (from
//! `Document::pump_timed`), allocation count + bytes per iteration (counting
//! global allocator), and - for the cold load - resident heap (live alloc minus
//! free).

use rwg::dom::StateKind;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use rwg::events::{Code, NamedKey};
use rwg::{CrudeText, Document, PumpStats, Size};

mod cssom;
mod dataset;
mod modules;
mod prelude;
mod splice;
#[cfg(feature = "table")]
mod table;
mod teardown;
#[cfg(feature = "vtree")]
mod tree;

// --- counting allocator ----------------------------------------------------

struct Counting;
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicU64 = AtomicU64::new(0); // alloc - free, for a resident estimate

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        unsafe {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(l.size() as u64, Relaxed);
            LIVE.fetch_add(l.size() as u64, Relaxed);
            System.alloc(l)
        }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe {
            LIVE.fetch_sub(l.size() as u64, Relaxed);
            System.dealloc(p, l)
        }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        unsafe {
            ALLOCS.fetch_add(1, Relaxed);
            if new > l.size() {
                BYTES.fetch_add((new - l.size()) as u64, Relaxed);
                LIVE.fetch_add((new - l.size()) as u64, Relaxed);
            } else {
                LIVE.fetch_sub((l.size() - new) as u64, Relaxed);
            }
            System.realloc(p, l, new)
        }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[derive(Clone, Copy)]
struct AllocSnap {
    n: u64,
    bytes: u64,
}
fn snap() -> AllocSnap {
    AllocSnap {
        n: ALLOCS.load(Relaxed),
        bytes: BYTES.load(Relaxed),
    }
}
fn since(s: AllocSnap) -> AllocSnap {
    AllocSnap {
        n: ALLOCS.load(Relaxed) - s.n,
        bytes: BYTES.load(Relaxed) - s.bytes,
    }
}
fn live_heap() -> u64 {
    LIVE.load(Relaxed)
}

// --- results -------------------------------------------------------------

struct Sample {
    nodes: usize,
    scenario: &'static str,
    restyle_ns: u64,
    layout_ns: u64,
    paint_ns: u64,
    total_ns: u64,
    allocs: u64,
    bytes: u64,
    /// resident heap after this step, if measured (cold load only)
    resident_bytes: Option<u64>,
}

impl Sample {
    fn to_json(&self) -> String {
        let mut s = format!(
            r#"{{"nodes":{},"scenario":"{}","restyle_ns":{},"layout_ns":{},"paint_ns":{},"total_ns":{},"allocs":{},"bytes":{}"#,
            self.nodes,
            self.scenario,
            self.restyle_ns,
            self.layout_ns,
            self.paint_ns,
            self.total_ns,
            self.allocs,
            self.bytes,
        );
        if let Some(r) = self.resident_bytes {
            s.push_str(&format!(r#","resident_bytes":{r}"#));
        }
        s.push('}');
        s
    }
}

// --- synthetic document --------------------------------------------------

/// A flat list of `n` **identical** sibling rows (same class, no structural
/// selectors) - the shape sibling style sharing targets: one cascade, `n-1`
/// refcount bumps.
fn make_list_html(n: usize) -> String {
    let mut s = String::with_capacity(n * 44 + 200);
    s.push_str(include_str!("html/list-start.html"));
    for _ in 0..n {
        s.push_str(include_str!("html/list-row.html"));
    }
    s.push_str(include_str!("html/div-end.html"));
    s
}

/// A moderately realistic tree: a header, then `rows` "cards", each with a
/// title, a body paragraph and a 6-item list. ~13 nodes per row.
fn make_html(rows: usize) -> String {
    let mut s = String::with_capacity(rows * 400 + 2000);
    s.push_str(include_str!("html/cards-style.html"));
    s.push_str(include_str!("html/cards-start.html"));
    for i in 0..rows {
        s.push_str(&format!(include_str!("html/card.html"), i = i, k = i % 5));
    }
    s.push_str(include_str!("html/div-end.html"));
    s
}

// --- measuring ---------------------------------------------------------

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort_unstable();
    v[v.len() / 2]
}

fn bench_pump(
    nodes: usize,
    scenario: &'static str,
    warmup: usize,
    iters: usize,
    mut setup: impl FnMut(&mut Document),
    doc: &mut Document,
) -> Sample {
    let mut mm = CrudeText;
    for _ in 0..warmup {
        setup(doc);
        let _ = doc.pump(&mut mm);
    }
    let (mut rs, mut ls, mut ps, mut ts) = (vec![], vec![], vec![], vec![]);
    let a0 = snap();
    for _ in 0..iters {
        setup(doc);
        let s: PumpStats = doc.pump_timed(&mut mm);
        rs.push(s.restyle);
        ls.push(s.layout);
        ps.push(s.paint);
        ts.push(s.total());
    }
    let da = since(a0);
    Sample {
        nodes,
        scenario,
        restyle_ns: median(rs).as_nanos() as u64,
        layout_ns: median(ls).as_nanos() as u64,
        paint_ns: median(ps).as_nanos() as u64,
        total_ns: median(ts).as_nanos() as u64,
        allocs: da.n / iters as u64,
        bytes: da.bytes / iters as u64,
        resident_bytes: None,
    }
}

fn bench_op(nodes: usize, scenario: &'static str, iters: usize, mut f: impl FnMut()) -> Sample {
    for _ in 0..iters.min(50) {
        f();
    }
    // the median of batch means (ADR-0171): one interrupt or page fault
    // spoils a batch, not the result
    let batches = iters.clamp(1, 10);
    let per_batch = (iters / batches).max(1);
    let mut means = Vec::with_capacity(batches);
    let a0 = snap();
    for _ in 0..batches {
        let t = Instant::now();
        for _ in 0..per_batch {
            f();
        }
        means.push(t.elapsed() / per_batch as u32);
    }
    let per = median(means);
    let iters = batches * per_batch;
    let da = since(a0);
    Sample {
        nodes,
        scenario,
        restyle_ns: 0,
        layout_ns: 0,
        paint_ns: 0,
        total_ns: per.as_nanos() as u64,
        allocs: da.n / iters as u64,
        bytes: da.bytes / iters as u64,
        resident_bytes: None,
    }
}

// These six scenarios specifically exercise a full cascade. Ordinary
// viewport probes must stay free to skip that work (ADR-0339).
fn full_restyle(d: &mut Document, width: f32) {
    d.set_viewport(Size::new(width, 700.));
    d.set_media(rwg::css::MediaContext {
        viewport_w: width,
        viewport_h: 700.,
        ..Default::default()
    });
}

fn run(rows: usize, out: &mut Vec<Sample>, load_only: bool) {
    let html = make_html(rows);
    let node_est = rows * 13 + 3;

    let lb = live_heap();
    // load + first full pump into a fresh document, LOADS times: the
    // median of each metric (ADR-0171) -- one cold run was the noisiest
    // number of the table; the last document stays for the scenarios below
    const LOADS: usize = 5;
    let mut doc = Document::new();
    {
        let mut mm = CrudeText;
        let (mut rs, mut ls, mut ps, mut ts) = (vec![], vec![], vec![], vec![]);
        let (mut allocs, mut bytes) = (vec![], vec![]);
        for _ in 0..LOADS {
            drop(std::mem::replace(&mut doc, Document::new()));
            doc.set_viewport(Size::new(1200.0, 900.0));
            let a0 = snap();
            let t = Instant::now();
            doc.load_html(&html);
            let s = doc.pump_timed(&mut mm);
            ts.push(t.elapsed());
            let da = since(a0);
            rs.push(s.restyle);
            ls.push(s.layout);
            ps.push(s.paint);
            allocs.push(da.n);
            bytes.push(da.bytes);
        }
        let resident = (live_heap() as i64 - lb as i64).max(0) as u64;
        allocs.sort_unstable();
        bytes.sort_unstable();
        out.push(Sample {
            nodes: node_est,
            scenario: "load_html",
            restyle_ns: median(rs).as_nanos() as u64,
            layout_ns: median(ls).as_nanos() as u64,
            paint_ns: median(ps).as_nanos() as u64,
            total_ns: median(ts).as_nanos() as u64,
            allocs: allocs[LOADS / 2],
            bytes: bytes[LOADS / 2],
            resident_bytes: Some(resident),
        });
    }

    if load_only {
        return;
    }

    let card0 = doc.query("#card-0").expect("card-0");
    let mid = doc.query(&format!("#card-{}", rows / 2)).expect("mid card");

    let mut on = false;
    out.push(bench_pump(
        node_est,
        "hover_toggle",
        3,
        40,
        |d| {
            on = !on;
            d.set_state(card0, StateKind::Hover, on);
        },
        &mut doc,
    ));

    // focus moving between two sibling cards: `:focus` / `:focus-within`
    // must touch only the two branches, not the shared ancestors (ADR-0077)
    let card1 = doc.query("#card-1").expect("card-1");
    let mut first = false;
    out.push(bench_pump(
        node_est,
        "focus_move",
        3,
        40,
        |d| {
            first = !first;
            d.set_focus(Some(if first { card0 } else { card1 }), true);
        },
        &mut doc,
    ));
    doc.set_focus(None, false);

    // Alt pressed / released: `:accesskeys` on the body (ADR-0133)
    let mut held = false;
    out.push(bench_pump(
        node_est,
        "alt_press",
        3,
        40,
        |d| {
            held = !held;
            let alt = rwg::events::Modifiers {
                alt: held,
                ..Default::default()
            };
            if held {
                d.key_down(NamedKey::Alt, Code::AltLeft, alt, false);
            } else {
                d.key_up(NamedKey::Alt, Code::AltLeft, alt);
            }
        },
        &mut doc,
    ));

    let mut w = 1200.0f32;
    out.push(bench_pump(
        node_est,
        "set_viewport",
        3,
        40,
        |d| {
            w = if w == 1200.0 { 1100.0 } else { 1200.0 };
            d.set_viewport(Size::new(w, 900.0));
        },
        &mut doc,
    ));

    let mut alt = false;
    out.push(bench_pump(
        node_est,
        "set_inner_html_mid",
        3,
        30,
        |d| {
            alt = !alt;
            let body = if alt {
                include_str!("html/changed-body.html")
            } else {
                "original body text here"
            };
            d.set_inner_html(mid, body);
        },
        &mut doc,
    ));

    // Many *independent* dirty nodes (one attr write per `<li>`): every one is
    // its own minimal restyle root. Stresses `restyle_roots` (review2 P2.1) -
    // the old O(flagged^2) covered-by check drowned the scoped-restyle win here.
    {
        let lis = doc.query_all("li");
        let mut flip = false;
        out.push(bench_pump(
            node_est,
            "scattered_dirty",
            3,
            30,
            |d| {
                let v = if flip { "a" } else { "b" };
                flip = !flip;
                for &li in &lis {
                    d.set_attribute(li, "data-k", v);
                }
            },
            &mut doc,
        ));
    }

    doc.set_state(card0, StateKind::Hover, false);
    let mut mm = CrudeText;
    doc.pump(&mut mm);

    out.push(bench_op(node_est, "hit_test_center", 20_000, || {
        std::hint::black_box(doc.hit_test(rwg::Point::new(600.0, 400.0)));
    }));
    out.push(bench_op(node_est, "needs_pump_clean", 20_000, || {
        std::hint::black_box(doc.needs_pump());
    }));
    // the accessibility tree a screen reader reads, built whole (ADR-0201)
    #[cfg(feature = "a11y")]
    {
        out.push(bench_op(node_est, "a11y_tree", 20, || {
            std::hint::black_box(doc.accessibility_tree(1.0));
        }));
        // Settle accessibility overscan before measuring unchanged polls.
        let mut sent = rwg::AccessibilitySent::default();
        doc.pump(&mut CrudeText);
        doc.accessibility_initial(None, 1.0, &mut sent);
        out.push(bench_op(node_est, "a11y_update", 20, || {
            std::hint::black_box(doc.accessibility_update(1.0, &mut sent));
        }));
    }

    // The real path behind a mouse move: hit-test -> `:hover` chain diff ->
    // restyle of the two cards -> incremental paint. Alternates between two
    // cards so every move changes the hovered element (`hover_toggle` above
    // sets the state directly and skips the hit-test / chain work).
    {
        let centre = |d: &Document, id: &str| {
            let r = d
                .viewport_rect_of(d.query(id).expect("card"))
                .expect("laid out");
            rwg::Point::new(r.x + r.w / 2.0, r.y + r.h / 2.0)
        };
        let pts = [centre(&doc, "#card-0"), centre(&doc, "#card-1")];
        let mut i = 0;
        out.push(bench_op(node_est, "pointer_hover", 400, || {
            i ^= 1;
            doc.pointer_moved(pts[i], Default::default(), 0);
            std::hint::black_box(doc.pump(&mut mm));
        }));
    }

    // Flat list of identical rows - the sibling-style-sharing shape. Measures a
    // repeated *full* restyle (viewport toggle) so restyle isn't drowned by the
    // one-time parse; layout still runs but the metric of interest is `restyle`.
    {
        let mut list = Document::new();
        list.set_viewport(Size::new(900.0, 700.0));
        list.load_html(&make_list_html(node_est / 2));
        list.pump(&mut mm);
        let mut vw = 900.0f32;
        out.push(bench_pump(
            node_est,
            "identical_list_restyle",
            3,
            30,
            |d| {
                vw = if vw == 900.0 { 880.0 } else { 900.0 };
                full_restyle(d, vw);
            },
            &mut list,
        ));
    }

    // The same list holding one element whose CSS animation has finished
    // (ADR-0097): the entry must stay so the animation doesn't restart, and
    // it shouldn't cost the restyle of every other row, nor an idle pump.
    {
        let mut list = Document::new();
        list.set_viewport(Size::new(900.0, 700.0));
        list.set_animation_time(0.0);
        list.load_html(&make_list_html(node_est / 2).replacen(
            include_str!("html/style-end.html"),
            include_str!("html/finished-animation.html"),
            1,
        ));
        list.pump(&mut mm);
        list.set_animation_time(1000.0);
        list.pump(&mut mm);
        let mut vw = 900.0f32;
        out.push(bench_pump(
            node_est,
            "finished_anim_restyle",
            3,
            30,
            |d| {
                vw = if vw == 900.0 { 880.0 } else { 900.0 };
                full_restyle(d, vw);
            },
            &mut list,
        ));
        out.push(bench_op(node_est, "finished_anim_idle_pump", 2_000, || {
            std::hint::black_box(list.pump(&mut mm));
        }));
    }

    // Spinners on `steps(12)` (ADR-0145): a second of a host's 60 Hz
    // frames, pumping only while `animating()` or when `next_timer_in` is
    // due - 12 pumps a second instead of 60.
    {
        let mut sp = Document::new();
        sp.set_viewport(Size::new(800.0, 600.0));
        sp.set_animation_time(0.0);
        let mut html = String::from(include_str!("html/stepped-animation-style.html"));
        for _ in 0..20 {
            html.push_str(include_str!("html/spinner.html"));
        }
        sp.load_html(&html);
        sp.pump(&mut mm);
        let mut t = 0.0;
        out.push(bench_op(node_est, "anim_steps_second", 20, || {
            let mut due = t;
            for _ in 0..60 {
                t += 1000.0 / 60.0;
                if sp.animating() || t >= due {
                    sp.set_animation_time(t);
                    std::hint::black_box(sp.pump(&mut mm));
                    due = sp.next_timer_in().map_or(f64::INFINITY, |ms| t + ms);
                }
            }
        }));
    }

    // Prose that actually wraps, at a viewport width toggled every pump so the
    // greedy line-break loop + per-run shaping (ADR-0039) re-run each frame.
    {
        let paras = (rows * 4).min(400);
        let mut pr = Document::new();
        pr.set_viewport(Size::new(480.0, 700.0));
        let mut html = String::from(include_str!("html/text-wrap-style.html"));
        for i in 0..paras {
            html.push_str(&format!(
                include_str!("html/text-wrap-paragraph.html"),
                i = i
            ));
        }
        pr.load_html(&html);
        pr.pump(&mut mm);
        let mut w = 480.0f32;
        out.push(bench_pump(
            paras,
            "text_wrap",
            3,
            25,
            |d| {
                w = if w == 480.0 { 460.0 } else { 480.0 };
                d.set_viewport(Size::new(w, 700.0));
            },
            &mut pr,
        ));
    }

    // A link in the prose hovered on and off, its `:hover` a background: an
    // inline element has no span of its own, so this repaints its block
    // (ADR-0235) - it repainted the whole page before.
    {
        let paras = (rows * 4).min(400);
        let mut lk = Document::new();
        lk.set_viewport(Size::new(480.0, 700.0));
        let mut html = String::from(include_str!("html/link-hover-style.html"));
        for i in 0..paras {
            html.push_str(&format!(
                include_str!("html/link-hover-paragraph.html"),
                i = i
            ));
        }
        lk.load_html(&html);
        lk.pump(&mut mm);
        let link = lk.query("#l0").expect("a link");
        let mut on = false;
        out.push(bench_pump(
            paras,
            "link_hover",
            3,
            40,
            |d| {
                on = !on;
                d.set_state(link, StateKind::Hover, on);
            },
            &mut lk,
        ));
    }

    // A transition frame (ADR-0094): 100 boxes mid-way through a
    // background-color transition, the clock advanced 16ms per frame. The
    // tick rebuilds each animated style and repaints the boxes; the
    // transition is long enough never to end inside the run.
    {
        let mut tr = Document::new();
        tr.set_viewport(Size::new(800.0, 600.0));
        tr.set_animation_time(0.0);
        let mut html = String::from(include_str!("html/transition-style.html"));
        for _ in 0..100 {
            html.push_str(include_str!("html/transition-row.html"));
        }
        tr.load_html(&html);
        tr.pump(&mut mm);
        let body = tr.body();
        let rows: Vec<_> = {
            let dom = tr.dom();
            dom.children(body)
                .filter(|&r| dom.node(r).is_element())
                .collect()
        };
        for r in rows {
            tr.set_attribute(r, "class", "r on");
        }
        tr.pump(&mut mm);
        let mut t = 0.0f64;
        out.push(bench_pump(
            node_est,
            "transition_frame",
            3,
            40,
            |d| {
                t += 16.0;
                d.set_animation_time(t);
            },
            &mut tr,
        ));
    }

    // A layout transition frame (ADR-0096): one box's width mid-way
    // through a transition among 300 rows - every frame relayouts.
    {
        let mut tl = Document::new();
        tl.set_viewport(Size::new(800.0, 600.0));
        tl.set_animation_time(0.0);
        let mut html = String::from(include_str!("html/layout-transition.html"));
        for _ in 0..300 {
            html.push_str(include_str!("html/transition-row.html"));
        }
        tl.load_html(&html);
        tl.pump(&mut mm);
        let m = tl.query("#m").expect("m");
        tl.set_attribute(m, "class", "r on");
        tl.pump(&mut mm);
        let mut t = 0.0f64;
        out.push(bench_pump(
            node_est,
            "transition_layout_frame",
            3,
            40,
            |d| {
                t += 16.0;
                d.set_animation_time(t);
            },
            &mut tl,
        ));
    }

    // Element scroll frame: repeated wheel-scroll -> pump. Incremental repaint
    // confined to the scroll frame's subtree. `rows` bounded to a realistic
    // scrollable panel (a huge single container would want virtualization).
    {
        let rows = (node_est / 2).min(250);
        let mut sc = Document::new();
        sc.set_viewport(Size::new(700.0, 500.0));
        sc.load_html(&format!(
            include_str!("html/scroll-panel.html"),
            make_list_html(rows)
                .split_once(include_str!("html/style-end.html"))
                .map(|(_, b)| b)
                .unwrap_or_default(),
        ));
        sc.pump(&mut mm);
        let sc_id = sc.query("#sc").expect("#sc");
        let mut down = true;
        out.push(bench_pump(
            node_est,
            "element_scroll",
            3,
            40,
            |d| {
                down = !down;
                d.scroll_by(sc_id, 0.0, if down { 40.0 } else { -40.0 });
            },
            &mut sc,
        ));
    }

    // Page scroll: the main card document scrolled up/down by 40px -> pump.
    // The page scroller has no CSS `overflow` of its own - this is the
    // whole-document translate path (ADR-0023), not the element-scroll one.
    {
        let mut down = true;
        out.push(bench_pump(
            node_est,
            "page_scroll",
            3,
            40,
            |d| {
                down = !down;
                let root = d.document();
                d.scroll_by(root, 0.0, if down { 40.0 } else { -40.0 });
            },
            &mut doc,
        ));
    }

    // Parsing a stylesheet on its own: rules sized like an app theme, with
    // `em` lengths and a hex colour per rule (ADR-0124). One rule per ~20
    // nodes, so the large run parses ~500 rules.
    {
        let rules = (node_est / 20).max(10);
        let mut css = String::new();
        for i in 0..rules {
            css.push_str(&format!(
                ".c{i} > .t{i}:hover {{ font-size: 1.2em; padding: 0.5em 1em;                  margin: 0 0 1em; color: #1a2b3c; border: 1px solid #ccc }}
"
            ));
        }
        out.push(bench_op(node_est, "css_parse", 20, || {
            std::hint::black_box(rwg::css::Stylesheet::parse(&css));
        }));
    }

    // The same list as `identical_list_restyle`, under range media queries
    // (ADR-0128): every restyle evaluates each `@media` per element.
    {
        let mut list = Document::new();
        list.set_viewport(Size::new(900.0, 700.0));
        list.load_html(&make_list_html(node_est / 2).replacen(
            include_str!("html/style-end.html"),
            include_str!("html/media-range-rules.html"),
            1,
        ));
        list.pump(&mut mm);
        let mut vw = 900.0f32;
        out.push(bench_pump(
            node_est,
            "media_range_restyle",
            3,
            30,
            |d| {
                vw = if vw == 900.0 { 880.0 } else { 900.0 };
                full_restyle(d, vw);
            },
            &mut list,
        ));
    }

    // Custom properties (ADR-0130): 40 on `:root`, a few long; each row sets
    // its own, so its inherited set is copied, and uses var() - restyled in
    // full.
    {
        let mut root = String::from(":root {");
        for i in 0..40 {
            if i % 8 == 0 {
                root.push_str(&format!(
                    " --v{i}: linear-gradient(90deg, #102030 0%, #405060 50%, #708090 100%);"
                ));
            } else {
                root.push_str(&format!(" --v{i}: {i}px;"));
            }
        }
        root.push_str(" --gap: 4px; }");
        let mut list = Document::new();
        list.set_viewport(Size::new(900.0, 700.0));
        list.load_html(&make_list_html(node_est / 2).replacen(
            include_str!("html/style-end.html"),
            // `:nth-child` keeps rows from sharing a style: each one forks
            &format!(include_str!("html/custom-property-rules.html"), root = root),
            1,
        ));
        list.pump(&mut mm);
        let mut vw = 900.0f32;
        out.push(bench_pump(
            node_est,
            "custom_props_restyle",
            3,
            30,
            |d| {
                vw = if vw == 900.0 { 880.0 } else { 900.0 };
                full_restyle(d, vw);
            },
            &mut list,
        ));
    }

    // Raw (deferred) properties on every row - `box-shadow`, `transform`,
    // `filter`, `mask` - restyled in full: each style carries their source
    // text (ST-32, ADR-0153). `:nth-child` keeps rows from sharing a style.
    {
        let mut list = Document::new();
        list.set_viewport(Size::new(900.0, 700.0));
        list.load_html(&make_list_html(node_est / 2).replacen(
            include_str!("html/style-end.html"),
            include_str!("html/raw-property-rules.html"),
            1,
        ));
        list.pump(&mut mm);
        let mut vw = 900.0f32;
        out.push(bench_pump(
            node_est,
            "raw_props_restyle",
            3,
            30,
            |d| {
                vw = if vw == 900.0 { 880.0 } else { 900.0 };
                full_restyle(d, vw);
            },
            &mut list,
        ));
    }

    // Parsing the bounded helpers: corner radii and `linear()` easings
    // (ADR-0128), one rule each per ~20 nodes.
    {
        let rules = (node_est / 20).max(10);
        let mut css = String::new();
        for i in 0..rules {
            css.push_str(&format!(
                ".r{i} {{ border-radius: 4px 8px; transition: opacity 1s                  linear(0, 0.25 40%, 0.5 60% 70%, 1) }}
"
            ));
        }
        out.push(bench_op(node_est, "css_parse_shapes", 20, || {
            std::hint::black_box(rwg::css::Stylesheet::parse(&css));
        }));
    }

    // Paragraphs holding atomic inline boxes (ADR-0139): two inline-block
    // badges and a button each, every one laid out on its own and placed
    // in the line; the viewport toggles so the lines re-wrap.
    {
        let paras = (node_est / 8).max(20);
        let mut html = String::from(include_str!("html/inline-atoms-style.html"));
        for i in 0..paras {
            html.push_str(&format!(
                include_str!("html/inline-atoms-paragraph.html"),
                i = i
            ));
        }
        let mut doc = Document::new();
        doc.set_viewport(Size::new(500.0, 700.0));
        doc.load_html(&html);
        doc.pump(&mut mm);
        let mut w = 500.0f32;
        out.push(bench_pump(
            node_est,
            "inline_atoms",
            3,
            25,
            |d| {
                w = if w == 500.0 { 380.0 } else { 500.0 };
                d.set_viewport(Size::new(w, 700.0));
            },
            &mut doc,
        ));
    }

    // Colour functions through the function registry (`color-mix()`,
    // ADR-0055 / ADR-0138), one rule per ~20 nodes.
    {
        let rules = (node_est / 20).max(10);
        let mut css = String::new();
        for i in 0..rules {
            css.push_str(&format!(
                ".m{i} {{ color: color-mix(in srgb, #102030 40%, white);                  background-color: color-mix(in srgb, rgb(10 20 30), blue 25%) }}
"
            ));
        }
        out.push(bench_op(node_est, "css_parse_color_mix", 20, || {
            std::hint::black_box(rwg::css::Stylesheet::parse(&css));
        }));
    }

    // Attribute selectors that compare a value (`[a=v]`, `^=`, `~=`, `|=`,
    // `*=`) over rows whose attributes differ, restyled in full: every
    // candidate rule reads the attribute through `ElementRef::attr`.
    {
        let n = node_est / 2;
        let mut html = String::from(include_str!("html/attribute-selector-style.html"));
        let states = ["open", "closed", "busy", "idle"];
        let kinds = ["warning", "info", "warn-soft"];
        let tags = ["a pinned b", "a b", "pinned"];
        let langs = ["en-GB", "de", "en"];
        for i in 0..n {
            html.push_str(&format!(
                include_str!("html/attribute-selector-row.html"),
                states[i % 4],
                kinds[i % 3],
                tags[i % 3],
                langs[i % 3],
                i = i
            ));
        }
        html.push_str(include_str!("html/div-end.html"));
        let mut list = Document::new();
        list.set_viewport(Size::new(900.0, 700.0));
        list.load_html(&html);
        list.pump(&mut mm);
        let mut vw = 900.0f32;
        out.push(bench_pump(
            node_est,
            "attr_selector_restyle",
            3,
            30,
            |d| {
                vw = if vw == 900.0 { 880.0 } else { 900.0 };
                full_restyle(d, vw);
            },
            &mut list,
        ));
    }

    textarea(node_est, out);

    script_events(rows, node_est, out);

    logview(node_est, out);
    #[cfg(feature = "animated-gif")]
    animated_frames(
        node_est,
        out,
        include_bytes!("../../images/assets/animated.gif"),
        "image/gif",
        "gif_frame",
        "gif_frame_pump",
        "gif_idle_pump",
    );
    #[cfg(feature = "animated-webp")]
    animated_frames(
        node_est,
        out,
        include_bytes!("../../images/assets/animated.webp"),
        "image/webp",
        "webp_frame",
        "webp_frame_pump",
        "webp_idle_pump",
    );
}

#[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
fn animated_frames(
    nodes: usize,
    out: &mut Vec<Sample>,
    bytes: &'static [u8],
    mime: &'static str,
    frame_scenario: &'static str,
    pump_scenario: &'static str,
    idle_scenario: &'static str,
) {
    use rwg::resources::{AppAssets, AppSchemeHandler, Response};
    struct Assets(&'static [u8], &'static str);
    impl AppAssets for Assets {
        fn get(&self, _: &str) -> Option<Response> {
            Some(Response::new(self.0.to_vec(), Some(self.1.into())))
        }
    }
    rwg::register_scheme(AppSchemeHandler::new(Assets(bytes, mime)));
    let mut doc = Document::new();
    doc.set_animation_time(0.0);
    doc.set_viewport(Size::new(1200.0, 900.0));
    doc.load_html(&format!(
        include_str!("html/animation-scene.html"),
        body = make_html(nodes / 13)
    ));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        doc.pump(&mut CrudeText);
        if doc
            .display_list()
            .iter()
            .any(|command| matches!(command, rwg::gfx::DrawCmd::Image { .. }))
        {
            break;
        }
        assert!(Instant::now() < deadline, "Animation did not load");
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut time = 0.0;
    out.push(bench_pump(
        nodes,
        frame_scenario,
        3,
        40,
        |doc| {
            time += 80.0;
            doc.set_animation_time(time);
        },
        &mut doc,
    ));
    // Include scheduling and slot-cache work, not just PumpStats phases.
    // bench_op also keeps sample-buffer allocations outside the measurement.
    out.push(bench_op(nodes, pump_scenario, 2000, || {
        time += 80.0;
        doc.set_animation_time(time);
        assert!(doc.pump(&mut CrudeText));
    }));
    out.push(bench_op(nodes, idle_scenario, 2000, || {
        doc.pump(&mut CrudeText);
    }));
}

/// A `<textarea>` holding one line per node (ADR-0141): loading the page,
/// typing a letter and deleting it in the middle of the text, and wheel
/// scrolling. Only the lines on screen are laid out.
fn textarea(node_est: usize, out: &mut Vec<Sample>) {
    let mut mm = CrudeText;
    let mut text = String::new();
    for i in 0..node_est {
        text.push_str(&format!(
            "{i:>6}  let value_{i} = compute(input[{i}], &config); // a typical line\n"
        ));
    }
    let html = format!(include_str!("html/textarea.html"), text = text);
    out.push(bench_op(node_est, "textarea_load", 5, || {
        let mut d = Document::new();
        d.set_viewport(Size::new(800.0, 600.0));
        d.load_html(&html);
        std::hint::black_box(d.pump(&mut mm));
    }));

    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 600.0));
    doc.load_html(&html);
    doc.pump(&mut mm);
    let t = doc.query("#t").expect("textarea");
    doc.set_focus(Some(t), true);
    let mid = (text.len() / 2) as f64;
    doc.invoke(t, "setSelectionRange", &[mid.into(), mid.into()]);
    doc.pump(&mut mm);
    let none = rwg::events::Modifiers::default();
    out.push(bench_op(node_est, "textarea_type", 400, || {
        doc.key_down('a', Code::KeyA, none, false);
        doc.key_down(NamedKey::Backspace, Code::Backspace, none, false);
        std::hint::black_box(doc.pump(&mut mm));
    }));

    let b = doc.box_of(t).expect("laid out");
    let p = rwg::Point::new(b.x + 20.0, b.y + 20.0);
    let mut down = true;
    out.push(bench_op(node_est, "textarea_scroll", 400, || {
        down = !down;
        doc.wheel(p, 0.0, if down { 120.0 } else { -120.0 }, none);
        std::hint::black_box(doc.pump(&mut mm));
    }));

    // highlighted (ADR-0141 section 5): typing a letter in the middle restyles its
    // line; opening a comment at the top and closing it again restyles every
    // line below, in budgeted batches until done
    doc.set_highlighter(t, BenchHighlighter);
    for _ in 0..50 {
        doc.pump(&mut mm);
    }
    doc.invoke(t, "setSelectionRange", &[mid.into(), mid.into()]);
    doc.pump(&mut mm);
    out.push(bench_op(node_est, "textarea_type_highlighted", 400, || {
        doc.key_down('a', Code::KeyA, none, false);
        doc.key_down(NamedKey::Backspace, Code::Backspace, none, false);
        std::hint::black_box(doc.pump(&mut mm));
    }));
    out.push(bench_op(node_est, "textarea_reopen_comment", 10, || {
        doc.invoke(t, "setSelectionRange", &[0.0.into(), 0.0.into()]);
        doc.key_down('/', Code::Slash, none, false);
        doc.key_down('*', Code::Digit8, none, false);
        while doc.needs_pump() {
            doc.pump(&mut mm);
        }
        doc.key_down(NamedKey::Backspace, Code::Backspace, none, false);
        doc.key_down(NamedKey::Backspace, Code::Backspace, none, false);
        while doc.needs_pump() {
            std::hint::black_box(doc.pump(&mut mm));
        }
    }));
}

/// Keywords and `/* ... */` comments across lines - a small, typical
/// line-state highlighter.
struct BenchHighlighter;
impl rwg::highlight::Highlighter for BenchHighlighter {
    type State = bool;
    fn start(&self) -> bool {
        false
    }
    fn line(&self, text: &str, inside: &bool, out: &mut rwg::highlight::LineStyle) -> bool {
        use rwg::highlight::HlRun;
        let mut inside = *inside;
        let mut from = 0;
        while from < text.len() {
            let rest = &text[from..];
            if inside {
                match rest.find("*/") {
                    Some(e) => {
                        out.runs.push(HlRun::new(from..from + e + 2, "comment"));
                        from += e + 2;
                        inside = false;
                    }
                    None => {
                        out.runs.push(HlRun::new(from..text.len(), "comment"));
                        break;
                    }
                }
            } else if let Some(s) = rest.find("/*") {
                from += s;
                inside = true;
            } else {
                break;
            }
        }
        for kw in ["let", "fn", "for"] {
            for (i, _) in text.match_indices(kw) {
                out.runs.push(HlRun::new(i..i + kw.len(), "kw"));
            }
        }
        if let Some(c) = text.find("//") {
            out.runs.push(HlRun::new(c..text.len(), "comment"));
        }
        inside
    }
}

/// The card document with scripting on, as every host runs it: a `click`
/// listener on each card and listeners on the heading. The events measured
/// pass through the script dispatch on every node of their path without a
/// listener of their own to fire.
fn script_events(rows: usize, node_est: usize, out: &mut Vec<Sample>) {
    let mut mm = CrudeText;
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1200.0, 900.0));
    doc.load_html(&make_html(rows).replacen(
        include_str!("html/script-heading.html"),
        include_str!("html/script-field.html"),
        1,
    ));
    doc.enable_script().expect("script");
    doc.eval_script(
        "document.querySelectorAll('.card').forEach(c => c.addEventListener('click', () => {}));\
         const h = document.querySelector('h1');\
         h.addEventListener('keydown', () => {});\
         h.addEventListener('mousemove', () => {});",
    )
    .expect("listeners");
    doc.pump(&mut mm);

    // `pointer_hover` with the script dispatch on the way
    {
        let centre = |d: &Document, id: &str| {
            let r = d
                .viewport_rect_of(d.query(id).expect("card"))
                .expect("laid out");
            rwg::Point::new(r.x + r.w / 2.0, r.y + r.h / 2.0)
        };
        let pts = [centre(&doc, "#card-0"), centre(&doc, "#card-1")];
        let mut i = 0;
        out.push(bench_op(node_est, "pointer_hover_script", 400, || {
            i ^= 1;
            doc.pointer_moved(pts[i], Default::default(), 0);
            std::hint::black_box(doc.pump(&mut mm));
        }));
    }

    // typing into a focused input: a letter, then Backspace, each a
    // keydown + keyup, then a frame
    {
        let field = doc.query("#field").expect("field");
        doc.set_focus(Some(field), true);
        doc.pump(&mut mm);
        let none = rwg::events::Modifiers::default();
        out.push(bench_op(node_est, "key_type_script", 400, || {
            doc.key_down('a', Code::KeyA, none, false);
            doc.key_up('a', Code::KeyA, none);
            doc.key_down(NamedKey::Backspace, Code::Backspace, none, false);
            doc.key_up(NamedKey::Backspace, Code::Backspace, none);
            std::hint::black_box(doc.pump(&mut mm));
        }));
    }
}

// --- rwg-logview (ADR-0063) ------------------------------------------

/// A synchronous [`rwg_logview::TextDocument`]: answers every request inside
/// `request()`, so the log-view scenarios time the view, not a thread hop.
struct SyncDoc {
    lines: Vec<String>,
    starts: Vec<u64>,
    sink: Option<rwg_logview::DocumentSink>,
    wrap: Option<u32>,
}

impl SyncDoc {
    fn new(n: usize) -> Self {
        let mut lines = Vec::with_capacity(n);
        let mut starts = Vec::with_capacity(n);
        let mut off = 0u64;
        for i in 0..n {
            let l = format!(
                "2026-10-10 12:{:02}:{:02}.{:03} INFO  request {i} served in {} ms req-{:04}",
                (i / 60) % 60,
                i % 60,
                i % 1000,
                i % 97,
                i % 10_000
            );
            starts.push(off);
            off += l.len() as u64 + 1;
            lines.push(l);
        }
        SyncDoc {
            lines,
            starts,
            sink: None,
            wrap: None,
        }
    }
}

impl rwg_logview::TextDocument for SyncDoc {
    fn attach(&mut self, sink: rwg_logview::DocumentSink) {
        sink.info(rwg_logview::DocumentInfo {
            size: self.starts.last().map_or(0, |s| s + 1) + 80,
            line_count: Some(self.lines.len() as u64),
            longest_line: 80,
        });
        self.sink = Some(sink);
    }
    fn set_wrap(&mut self, columns: Option<u32>) {
        self.wrap = columns;
    }
    fn request(&mut self, r: rwg_logview::LinesRequest) {
        use rwg_logview::{Direction, LineAnchor};
        let n = self.lines.len();
        let k = match r.anchor {
            LineAnchor::Offset(x) => self.starts.partition_point(|&s| s < x),
            LineAnchor::Index(i) => (i as usize).min(n),
            LineAnchor::End => n,
        };
        let range = match r.direction {
            Direction::Forward => k..(k + r.count).min(n),
            Direction::Backward => k.saturating_sub(r.count)..k,
        };
        let limit = self.wrap.unwrap_or(4096) as usize;
        let lines = range
            .clone()
            .map(|i| {
                let runs = vec![rwg_logview::memory::LineRun {
                    range: 24..29,
                    style: Some("info".into()),
                    tip: Some("level".into()),
                    ..Default::default()
                }];
                rwg_logview::DocLine {
                    offset: self.starts[i],
                    index: Some(i as u64),
                    parts: rwg_logview::memory::split_parts(&self.lines[i], &runs, limit),
                }
            })
            .collect();
        if let Some(s) = &self.sink {
            s.lines(rwg_logview::LinesReply {
                id: r.id,
                lines,
                reached_start: range.start == 0,
                reached_end: range.end >= n,
            });
        }
    }
}

/// `logview_scroll`: a wheel notch (3 rows) inside the cached window -> pump
/// (behavior frame + incremental repaint of the view). `logview_jump`: a
/// scroll to another part of the document -> the request, the reply, and the
/// two pumps that rebuild the cache and shape one screen. Total time per
/// call (a behavior's `on_frame` isn't part of `PumpStats`).
///
/// The document has `node_est` lines - 991 in the "1k" section - and the
/// jump sequence `k = (k + 7919) % lines` differs per size, so the two sizes
/// don't do the same work (near-end replies, prefetches, allocations).
/// `SyncDoc` splits lines on the UI thread, which a real document does on
/// its own worker: `split_parts` cost shows up here, not in an app's frame.
fn logview(node_est: usize, out: &mut Vec<Sample>) {
    let mut mm = CrudeText;
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1000.0, 700.0));
    doc.load_html(include_str!("html/logview.html"));
    let views = rwg_logview::install(&mut doc);
    let node = doc.query("#log").expect("#log");
    let lines = node_est;
    let handle = views.bind(&mut doc, node, SyncDoc::new(lines));
    for _ in 0..4 {
        doc.pump(&mut mm);
    }
    let at = rwg::Point::new(300.0, 300.0);
    doc.pointer_moved(at, Default::default(), 0);
    // get into the middle so both directions stay inside the cache
    handle.scroll_to(rwg_logview::LineAnchor::Index(lines as u64 / 2));
    for _ in 0..4 {
        doc.pump(&mut mm);
    }

    let mut down = true;
    out.push(bench_op(node_est, "logview_scroll", 200, || {
        down = !down;
        let dy = if down { 54.0 } else { -54.0 };
        doc.wheel(at, 0.0, dy, Default::default());
        doc.pump(&mut mm);
    }));

    let mut k = 0u64;
    out.push(bench_op(node_est, "logview_jump", 100, || {
        k = (k + 7919) % lines as u64;
        handle.scroll_to(rwg_logview::LineAnchor::Index(k));
        doc.pump(&mut mm);
        doc.pump(&mut mm);
    }));
}

// --- reporting -------------------------------------------------------

fn fmt_bytes(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.1} MiB", b as f64 / (1u64 << 20) as f64)
    } else if b >= 1 << 10 {
        format!("{:.1} KiB", b as f64 / (1u64 << 10) as f64)
    } else {
        format!("{b} B")
    }
}
fn fmt_ns(ns: u64) -> String {
    let d = Duration::from_nanos(ns);
    format!("{d:.3?}")
}

/// How fast this machine is right now (ADR-0171): a fixed workload that
/// doesn't touch rwg's code -- generate, sort and sum 200k pseudo-random
/// numbers -- the median of `reps` runs. `xtask bench` divides timing
/// deltas by the ratio of two runs' calibrations, so a slower machine state
/// (power plan, thermals, another process) isn't flagged as a regression.
fn calibration_runs(reps: usize, times: &mut Vec<Duration>) {
    for _ in 0..reps {
        let t = Instant::now();
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut v: Vec<u64> = (0..200_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x
            })
            .collect();
        v.sort_unstable();
        std::hint::black_box(v.iter().fold(0u64, |a, b| a.wrapping_add(*b)));
        times.push(t.elapsed());
    }
}

fn print_table(samples: &[Sample]) {
    let mut cur = usize::MAX;
    for s in samples {
        if s.nodes != cur {
            cur = s.nodes;
            if cur == 0 {
                println!("\n=== machine ===");
            } else {
                println!("\n=== ~{cur} DOM nodes ===");
            }
        }
        if s.restyle_ns | s.layout_ns | s.paint_ns != 0 || s.scenario == "load_html" {
            print!(
                "  {:<20} restyle {:>9}  layout {:>9}  paint {:>9}  total {:>9}",
                s.scenario,
                fmt_ns(s.restyle_ns),
                fmt_ns(s.layout_ns),
                fmt_ns(s.paint_ns),
                fmt_ns(s.total_ns),
            );
        } else {
            print!("  {:<20} {:>54}/call", s.scenario, fmt_ns(s.total_ns));
        }
        println!(
            "   alloc {:>7}  {:>9}{}",
            s.allocs,
            fmt_bytes(s.bytes),
            s.resident_bytes
                .map(|r| format!("   resident {}", fmt_bytes(r)))
                .unwrap_or_default(),
        );
    }
    println!("\n(build with --release; debug numbers are ~10x)");
}

// Separate the first structural edit from repeated inline replacements.
// Drop the source string before sampling the document's live heap.
fn inner_samples() -> Vec<Sample> {
    let mut samples = Vec::with_capacity(6);
    for n in [1_000, 10_000, 100_000] {
        let rows = (n - 3) / 13;
        let start = live_heap();
        let mut doc = Document::new();
        doc.set_viewport(Size::new(1200., 900.));
        doc.load_html(&make_html(rows));
        doc.pump(&mut CrudeText);
        let mid = doc.query(&format!("#card-{}", rows / 2)).unwrap();
        let mut alt = false;
        for (scenario, warmup, iters) in [("inner_first", 0, 1), ("set_inner_html_mid", 4, 9)] {
            let mut sample = bench_pump(
                rows * 13 + 3,
                scenario,
                warmup,
                iters,
                |d| {
                    alt = !alt;
                    d.set_inner_html(
                        mid,
                        if alt {
                            include_str!("html/changed-body.html")
                        } else {
                            "original body text here"
                        },
                    );
                },
                &mut doc,
            );
            sample.resident_bytes = Some(live_heap().saturating_sub(start));
            samples.push(sample);
        }
    }
    samples
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let json = args.iter().any(|a| a == "--json");
    let inner = args.iter().any(|a| a == "--inner-only");
    let load_only = args.iter().any(|a| a == "--load-only");
    let sizes = {
        let n: Vec<usize> = args.iter().filter_map(|a| a.parse().ok()).collect();
        if n.is_empty() { vec![1000, 10_000] } else { n }
    };
    if load_only || inner || args.iter().any(|a| a == "--splice-only") {
        let samples = if load_only {
            let mut samples = Vec::new();
            for nodes in sizes {
                run(nodes / 13, &mut samples, true);
            }
            samples
        } else if inner {
            inner_samples()
        } else {
            splice::run()
        };
        if json {
            for sample in samples {
                println!("{}", sample.to_json());
            }
        } else {
            print_table(&samples);
        }
        return;
    }
    #[cfg(feature = "vtree")]
    if args.iter().any(|a| a == "--tree-only") {
        let mut samples = Vec::new();
        tree::run(&mut samples);
        if json {
            for sample in samples {
                println!("{}", sample.to_json());
            }
        } else {
            print_table(&samples);
        }
        return;
    }
    #[cfg(feature = "table")]
    if args.iter().any(|a| a == "--table-only") {
        let mut samples = Vec::new();
        table::run(&mut samples);
        if json {
            for sample in samples {
                println!("{}", sample.to_json());
            }
        } else {
            print_table(&samples);
        }
        return;
    }
    let mut samples = Vec::new();
    // the machine's speed, before and after the scenarios (ADR-0171)
    let mut cal = Vec::new();
    calibration_runs(9, &mut cal);
    let cssom_only = args.iter().any(|a| a == "--cssom-only");
    let dataset_only = args.iter().any(|a| a == "--dataset-only");
    let teardown_only = args.iter().any(|a| a == "--teardown-only");
    let modules_only = args.iter().any(|a| a == "--modules-only");
    if !modules_only
        && !teardown_only
        && !cssom_only
        && !dataset_only
        && !args.iter().any(|a| a == "--prelude-only")
    {
        for rows in sizes {
            run(rows / 13, &mut samples, false); // node count is rows*13; pass rows
        }
    }
    if !modules_only && !teardown_only && !cssom_only && !dataset_only {
        for nodes in [100, 1000] {
            prelude::run(nodes, &mut samples);
        }
    }
    if !modules_only
        && !teardown_only
        && !dataset_only
        && !args.iter().any(|a| a == "--prelude-only")
    {
        cssom::run(&mut samples);
    }
    if !modules_only && !teardown_only && !cssom_only && !args.iter().any(|a| a == "--prelude-only")
    {
        dataset::run(&mut samples);
    }
    if !modules_only
        && (teardown_only
            || !cssom_only && !dataset_only && !args.iter().any(|a| a == "--prelude-only"))
    {
        teardown::run(&mut samples);
    }
    if modules_only
        || !teardown_only
            && !cssom_only
            && !dataset_only
            && !args.iter().any(|a| a == "--prelude-only")
    {
        modules::run(&mut samples);
    }
    calibration_runs(9, &mut cal);
    samples.insert(
        0,
        Sample {
            nodes: 0,
            scenario: "calibration",
            restyle_ns: 0,
            layout_ns: 0,
            paint_ns: 0,
            total_ns: median(cal).as_nanos() as u64,
            allocs: 0,
            bytes: 0,
            resident_bytes: None,
        },
    );

    if json {
        for s in &samples {
            println!("{}", s.to_json());
        }
    } else {
        print_table(&samples);
    }
}
