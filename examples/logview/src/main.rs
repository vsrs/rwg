//! `rwg-logview` demo (ADR-0063): 200 000 generated log lines served by a
//! `MemoryDocument` from its own thread with a simulated 15 ms disk latency
//! and a line index that "finishes counting" after 3 s (line numbers show
//! `-` until then), plus a writer thread appending a line every ~400 ms -
//! press End (or "Follow") to `tail -f` it.
//!
//! Hover a level (`ERROR`, `WARN`, ...) or a `req-...` id for a tooltip; click
//! a URL for the action callback (shown in the status bar). Every 500th line
//! is very long: toggle Wrap, or scroll it horizontally (Shift+wheel,
//! <-/->, the bottom scrollbar).
//!
//!   cargo run -p rwg-example-logview --bin logview

use rwg::dom::State;
use std::time::Duration;

use rwg_logview::LineAnchor;
use rwg_logview::memory::{LineRun, MemoryDocument, MemoryOptions};

const PAGE: &str = include_str!("page.html");

const LEVELS: [(&str, &str); 4] = [
    ("DEBUG", "Diagnostic detail, normally hidden in production."),
    ("INFO", "Routine operational message."),
    (
        "WARN",
        "Something unexpected that the service recovered from.",
    ),
    (
        "ERROR",
        "A request or job failed.\nCheck the request id for the full trace.",
    ),
];

/// One generated log line; `i` drives the pseudo-random content.
fn line(i: u64) -> String {
    let h = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let level = LEVELS[match h % 20 {
        0 => 3,
        1..=3 => 2,
        4..=9 => 0,
        _ => 1,
    }]
    .0;
    let (hh, mm, ss, ms) = (
        (i / 3_600_000) % 24,
        (i / 60_000) % 60,
        (i / 1000) % 60,
        i % 1000,
    );
    let mut s = format!("2026-10-10 {hh:02}:{mm:02}:{ss:02}.{ms:03} {level:<5} ");
    match h % 4 {
        0 => s.push_str(&format!(
            "GET /api/items/{} 200 in {} ms req-{:04}",
            h % 9973,
            h % 300,
            h % 10_000
        )),
        1 => s.push_str(&format!(
            "cache miss for key user:{} - fetching https://example.com/users/{}",
            h % 5000,
            h % 5000
        )),
        2 => s.push_str(&format!(
            "worker {} picked job {} req-{:04}",
            h % 8,
            h % 100_000,
            h % 10_000
        )),
        _ => s.push_str(&format!(
            "connection pool: {} active, {} idle",
            h % 32,
            h % 16
        )),
    }
    if i % 500 == 499 {
        s.push_str(" payload=");
        for k in 0..60 {
            s.push_str(&format!("{{\"k{k}\":{}}}", (h >> (k % 32)) & 0xffff));
        }
    }
    s
}

fn decorator() -> impl Fn(&str) -> Vec<LineRun> + Send + Sync + 'static {
    |text: &str| {
        let mut runs = Vec::new();
        // timestamp
        if text.len() >= 23 && text.as_bytes()[4] == b'-' {
            runs.push(LineRun {
                range: 0..23,
                style: Some("ts".into()),
                ..LineRun::default()
            });
        }
        // level
        for (name, tip) in LEVELS {
            if let Some(i) = text.get(24..).and_then(|t| t.find(name)).map(|i| i + 24)
                && i < 30
            {
                runs.push(LineRun {
                    range: i..i + name.len(),
                    style: Some(name.to_ascii_lowercase().into()),
                    tip: Some(tip.into()),
                    ..LineRun::default()
                });
                break;
            }
        }
        // request ids and URLs
        let mut find_all = |needle: &str, style: &str, url: bool| {
            let mut from = 0;
            while let Some(i) = text[from..].find(needle).map(|i| i + from) {
                let end = text[i..]
                    .find(|c: char| c.is_whitespace())
                    .map_or(text.len(), |e| i + e);
                let word = &text[i..end];
                runs.push(LineRun {
                    range: i..end,
                    style: Some(style.into()),
                    tip: Some(if url {
                        format!("Open {word}").into()
                    } else {
                        format!("Request {word}\nClick a URL to see the action callback.").into()
                    }),
                    action: url.then(|| word.into()),
                });
                from = end;
            }
        };
        find_all("req-", "req", false);
        find_all("https://", "url", true);
        if let Some(i) = text.find(" payload=") {
            runs.push(LineRun {
                range: i + 1..text.len(),
                style: Some("long".into()),
                ..LineRun::default()
            });
        }
        runs.sort_by_key(|r| r.range.start);
        // drop overlaps (keep the earlier run)
        let mut last_end = 0;
        runs.retain(|r| {
            let keep = r.range.start >= last_end;
            if keep {
                last_end = r.range.end;
            }
            keep
        });
        runs
    }
}

fn main() {
    rwg::Window::builder()
        .size(1000.0, 680.0)
        .html(PAGE)
        .on_ready(|_, doc| {
            let views = rwg_logview::install(doc);
            let log = doc.query("#log").expect("#log");
            let (mem, writer) = MemoryDocument::new(
                decorator(),
                MemoryOptions {
                    latency: Duration::from_millis(15),
                    index_delay: Some(Duration::from_secs(3)),
                    ..MemoryOptions::default()
                },
            );
            let handle = views.bind(doc, log, mem);

            // the initial 200k lines, then a slow trickle (tail -f)
            std::thread::spawn(move || {
                let mut text = String::with_capacity(24 << 20);
                for i in 0..200_000 {
                    text.push_str(&line(i));
                    text.push('\n');
                }
                writer.append(&text);
                let mut i = 200_000u64;
                loop {
                    std::thread::sleep(Duration::from_millis(400));
                    writer.append(&format!("{}\n", line(i)));
                    i += 1;
                }
            });

            let status = doc.query("#status").expect("#status");
            handle.on_action(move |doc, a| {
                eprintln!("action: {a:?}");
                let n = a
                    .line_index
                    .map_or("-".to_string(), |i| (i + 1).to_string());
                let msg = format!("action: {} (line {n}, column {})", a.action, a.column + 1);
                doc.set_text(status, &msg);
            });

            let toggle =
                |doc: &mut rwg::Document,
                 id: &str,
                 f: Box<dyn Fn(&rwg_logview::LogViewHandle) -> bool>| {
                    let node = doc.query(id).expect("button");
                    let h = handle.clone();
                    doc.on(node, rwg::events::EventKind::Click, move |ctx, _| {
                        let on = f(&h);
                        ctx.set_state(node, State::custom("on"), on);
                    });
                };
            toggle(
                doc,
                "#wrap",
                Box::new(|h| {
                    let on = !h.wrap();
                    h.set_wrap(on);
                    on
                }),
            );
            toggle(
                doc,
                "#numbers",
                Box::new(|h| {
                    let on = !h.line_numbers();
                    h.set_line_numbers(on);
                    on
                }),
            );
            toggle(
                doc,
                "#follow",
                Box::new(|h| {
                    let on = !h.is_following();
                    h.set_follow(on);
                    on
                }),
            );
            let top = doc.query("#top").expect("#top");
            let h = handle.clone();
            doc.on(top, rwg::events::EventKind::Click, move |_, _| {
                h.scroll_to(LineAnchor::Offset(0))
            });
            // keep the Follow toggle in sync when the user starts / stops
            // following (End, scrolling onto the end or away from it)
            let follow = doc.query("#follow").expect("#follow");
            handle.on_follow_changed(move |doc, on| doc.set_state(follow, State::custom("on"), on));
            let numbers = doc.query("#numbers").expect("#numbers");
            doc.set_state(numbers, State::custom("on"), true);
            doc.set_focus(Some(log), false);
        })
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
