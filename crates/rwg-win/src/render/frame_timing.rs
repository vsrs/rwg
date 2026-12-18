//! Ignored Windows CPU benchmark. Run with --test-threads=1 in release.
//! Timings include Direct2D EndDraw on WIC, excluding presentation.
use super::*;
use rwg_engine::Document;
use rwg_text::DWriteText;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Instant;

// Test binary only. Count Rust heap traffic on the drawing thread, excluding
// native WIC/DirectWrite storage and the test harness on other threads.
#[derive(Clone, Copy, Default)]
struct Heap {
    allocs: usize,
    bytes: usize,
    live: isize,
}

thread_local! {
    static HEAP: Cell<Heap> = const { Cell::new(Heap { allocs: 0, bytes: 0, live: 0 }) };
}

fn heap() -> Heap {
    HEAP.with(Cell::get)
}

struct Counting;

#[global_allocator]
static COUNTING: Counting = Counting;

// SAFETY: all operations pass the original pointers and layouts through to
// System. The counters use constant-initialized, non-allocating thread locals.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller provided a valid non-zero layout.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            account(0, layout.size());
        }
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the pointer and layout came from this allocator.
        unsafe { System.dealloc(ptr, layout) };
        account(layout.size(), 0);
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller provided the original allocation and valid size.
        let result = unsafe { System.realloc(ptr, layout, size) };
        if !result.is_null() {
            account(layout.size(), size);
        }
        result
    }
}

fn account(old: usize, new: usize) {
    HEAP.with(|h| {
        let mut v = h.get();
        v.allocs = v.allocs.wrapping_add(usize::from(new != 0));
        v.bytes = v.bytes.wrapping_add(new.saturating_sub(old));
        v.live = v.live.wrapping_add(new as isize).wrapping_sub(old as isize);
        h.set(v);
    });
}

fn measure(
    name: &str,
    doc: &mut Document,
    text: &mut DWriteText,
    renderer: &mut Renderer,
    mut event: impl FnMut(&mut Document, usize),
) {
    let mut samples = [[0i64; 21]; 10];
    let mut first_paint = 0;
    let mut partial = 0;
    let size = doc.viewport();
    let client = Rect::new(0., 0., size.w, size.h);
    for i in 0..25 {
        let before = heap();
        let start = Instant::now();
        event(doc, i);
        let input = start.elapsed();
        let stats = doc.pump_timed(text);
        let pumped = start.elapsed();
        assert!(stats.changed, "{name} did not repaint");
        // Model damage_to_client_rect at 100% DPI and the update region
        // returned by BeginPaint. Never turn offscreen damage into a full draw.
        let clip = stats.damage.map(|d| {
            Rect::from_ltrb(
                d.x.floor() - 1.,
                d.y.floor() - 1.,
                d.right().ceil() + 1.,
                d.bottom().ceil() + 1.,
            )
            .intersection(client)
            .expect("scenario must change visible pixels")
        });
        renderer
            .render(Some(Color::WHITE), doc.display_list(), clip, None, None)
            .unwrap();
        let total = start.elapsed();
        let after = heap();
        if i == 0 {
            first_paint = stats.paint.as_nanos();
        }
        if i >= 4 {
            partial += usize::from(clip.is_some_and(|r| r != client));
            let row = [
                input.as_nanos() as i64,
                stats.restyle.as_nanos() as i64,
                stats.layout.as_nanos() as i64,
                stats.paint.as_nanos() as i64,
                (pumped - input).as_nanos() as i64,
                (total - pumped).as_nanos() as i64,
                total.as_nanos() as i64,
                (after.allocs - before.allocs) as i64,
                (after.bytes - before.bytes) as i64,
                (after.live - before.live) as i64,
            ];
            for (column, value) in samples.iter_mut().zip(row) {
                column[i - 4] = value;
            }
        }
    }
    let medians = samples.map(|mut c| {
        c.sort_unstable();
        c[10]
    });
    eprintln!("frame {name} partial={partial}/21 {medians:?}");
    eprintln!("first_paint_ns {name} {first_paint}");
}

#[test]
#[ignore]
fn inner_frame_timing() {
    let (mut r, _bitmap) = Renderer::new_offscreen(1200, 900).unwrap();
    let mut text = DWriteText::new().unwrap();
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1200., 900.));
    let mut html = String::from("<style>body{margin:0}div{background:#eee}</style>");
    html.push_str(&"<div>the quick brown fox jumps over the lazy dog</div>".repeat(5000));
    doc.load_html(&html);
    doc.pump(&mut text);
    let row = doc.query("div").unwrap();
    r.render(Some(Color::WHITE), doc.display_list(), None, None, None)
        .unwrap();
    measure("inner", &mut doc, &mut text, &mut r, |d, i| {
        d.set_inner_html(
            row,
            if i % 2 == 0 {
                "<i>changed</i> body text"
            } else {
                "original body text here"
            },
        );
    });
}

#[test]
#[ignore]
fn retained_frame_timing() {
    const ROWS: usize = 100_000;
    let size = Size::new(1200., 800.);
    let (mut r, _bitmap) = Renderer::new_offscreen(1200, 800).unwrap();
    let mut text = DWriteText::new().unwrap();
    let mut doc = Document::new();
    doc.set_viewport(size);
    let html = format!(
        "<style>body{{margin:0}}div{{height:20px;background:#eee}}\
        div:hover{{background:#abc}}div.hot{{background:#803}}</style>{}<input type=text value=abc>",
        "<div></div>".repeat(ROWS)
    );
    doc.load_html(&html);
    doc.pump(&mut text);
    let rows = doc.query_all("div");
    assert_eq!(rows.len(), ROWS);
    let field = doc.query("input").unwrap();
    let page = doc.document();
    let list = doc.display_list();
    assert!(list.spans().len() >= ROWS && list.len() >= ROWS);
    eprintln!(
        "scene rows={ROWS} spans={} commands={}",
        list.spans().len(),
        list.len()
    );
    eprintln!(
        "frame columns: input_ns restyle_ns layout_ns paint_ns pump_ns render_ns total_ns allocs bytes live_delta"
    );
    let before = heap().live;
    let start = Instant::now();
    r.render(Some(Color::WHITE), list, None, None, None)
        .unwrap();
    let first = start.elapsed().as_nanos();
    eprintln!("first_full_ns {first} retained {}", heap().live - before);
    for (name, at) in [("hover_top", 0), ("hover_end", ROWS - 40)] {
        doc.scroll_to(page, 0., at as f32 * 20., false);
        doc.pump(&mut text);
        r.render(Some(Color::WHITE), doc.display_list(), None, None, None)
            .unwrap();
        let pts = [at + 2, at + 3].map(|i| {
            let b = doc.viewport_rect_of(rows[i]).unwrap();
            assert!(b.y >= 0. && b.bottom() <= size.h);
            Point::new(10., b.y + 10.)
        });
        let initial = heap().live;
        // Measure the first query separately (including lazy bounds at the
        // top), then the same two targets as pointer_moved, without dispatch.
        let mut hits = [0; 21];
        for i in 0..25 {
            let start = Instant::now();
            let hit = doc.hit_test(pts[i % 2]);
            let ns = start.elapsed().as_nanos();
            assert_eq!(hit, Some(rows[at + 2 + i % 2]));
            if i == 0 {
                eprintln!("first_hit_ns {name} {ns}");
            }
            if i >= 4 {
                hits[i - 4] = ns;
            }
        }
        hits.sort_unstable();
        eprintln!(
            "hit_ns {name} {} retained {}",
            hits[10],
            heap().live - initial
        );
        measure(name, &mut doc, &mut text, &mut r, |d, i| {
            d.pointer_moved(pts[i % 2], Default::default(), 0);
        });
        eprintln!("retained {name} {}", heap().live - initial);
    }
    measure("cell", &mut doc, &mut text, &mut r, |d, i| {
        d.set_attribute(
            rows[ROWS - 20],
            "class",
            if i % 2 == 0 { "hot" } else { "" },
        );
    });
    let mut seed = 42u32;
    measure("random100", &mut doc, &mut text, &mut r, |d, _| {
        for j in 0..100 {
            // One distinct random row per band. Always include a visible change.
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let row = if j == 99 {
                ROWS - 10
            } else {
                j * 1000 + (seed as usize % 1000)
            };
            let node = rows[row];
            let hot = d.dom().node(node).as_element().unwrap().attr("class") == Some("hot");
            d.set_attribute(node, "class", if hot { "" } else { "hot" });
        }
    });
    measure("scroll", &mut doc, &mut text, &mut r, |d, i| {
        d.scroll_by(page, 0., if i % 2 == 0 { -20. } else { 20. });
    });
    doc.scroll_to(page, 0., ROWS as f32 * 20., false);
    doc.set_focus(Some(field), true);
    doc.pump(&mut text);
    r.render(Some(Color::WHITE), doc.display_list(), None, None, None)
        .unwrap();
    measure("caret", &mut doc, &mut text, &mut r, |d, _| {
        assert!(d.blink_caret());
    });
}
