use super::*;

#[test]
#[ignore]
fn glyph_replay_timing() {
    let mut html = String::from("<style>body{margin:0;font:13px Segoe UI}p{margin:0}</style>");
    for i in 0..150 {
        html.push_str(&format!("<p>Save · Open file {i}</p>"));
    }
    for i in 0..40 {
        html.push_str(&format!(
            "<p style='white-space:nowrap'>2026-10-20 12:00:{i:02}.123 INFO worker[{i}] request /api/v1/items?page={i} done in {i}ms status=200 bytes=1024 user=alice agent=rwg/0.1 trace=0123456789abcdef</p>"
        ));
    }
    for _ in 0..20 {
        html.push_str("<p>日本語のテキストと中文文本，한국어 텍스트</p>");
    }
    for _ in 0..20 {
        html.push_str("<p>Emoji 😀 🎉 👩‍💻 ✅ 🚀 in a line</p>");
    }
    let mut d = rwg_engine::Document::new();
    d.set_viewport(rwg_geom::Size::new(1000.0, 4000.0));
    d.load_html(&html);
    let mut m = rwg_text::DWriteText::new().expect("dwrite");
    d.pump(&mut m);
    let (mut r, _bitmap) = Renderer::new_offscreen(1000, 4000).expect("offscreen renderer");
    let replay = |r: &mut Renderer| {
        // SAFETY: D2D call on this renderer's own target
        unsafe {
            r.rt.BeginDraw();
            r.rt.Clear(Some(&colf(Color::WHITE)));
        }
        d.display_list().replay(r);
        // SAFETY: as above
        unsafe { r.rt.EndDraw(None, None) }.expect("EndDraw");
    };
    for _ in 0..5 {
        replay(&mut r);
    }
    let mut best = f64::MAX;
    for _ in 0..5 {
        let t = std::time::Instant::now();
        for _ in 0..40 {
            replay(&mut r);
        }
        best = best.min(t.elapsed().as_secs_f64() * 1000.0 / 40.0);
    }
    eprintln!("glyph replay: {best:.3} ms");
}

// A retained table. One label and four fills per cell, ten columns.
// The viewport is fixed as more rows are recorded below the fold.
fn table(commands: usize, nested: bool) -> DisplayList {
    let size = Size::new(1200., 800.);
    let mut doc = rwg_engine::Document::new();
    doc.set_viewport(size);
    doc.load_html("<style>body{font:13px Segoe UI}</style>Inventory 42");
    doc.pump(&mut rwg_text::DWriteText::new().expect("DirectWrite"));
    let runs = doc
        .display_list()
        .cmds()
        .iter()
        .find_map(|cmd| match cmd {
            rwg_gfx::DrawCmd::Glyphs { runs, .. } => Some(runs),
            _ => None,
        })
        .expect("shaped label");
    let mut c = rwg_gfx::RecordingCanvas::new(size);
    if nested {
        c.push_transform(Affine::IDENTITY);
    }
    for cell in 0..commands / 5 {
        let x = (cell % 10) as f32 * 120.;
        let y = (cell / 10) as f32 * 28.;
        if nested {
            if cell % 10 == 0 {
                c.enter_node(1_000_000 + cell as u64);
                c.push_clip_rect(Rect::new(0., y, 1200., 28.), Corners::ZERO);
            }
            c.enter_node(cell as u64);
        }
        c.fill_rect(Rect::new(x, y, 120., 28.), Color::WHITE);
        c.fill_rect(Rect::new(x, y, 119., 1.), Color::rgb(180, 190, 210));
        c.fill_rect(Rect::new(x, y, 1., 28.), Color::rgb(180, 190, 210));
        c.fill_rect(Rect::new(x + 4., y + 8., 4., 12.), Color::rgb(40, 100, 160));
        c.draw_glyphs(Point::new(x + 12., y + 19.), runs, Color::BLACK);
        if nested {
            c.leave_node();
            if cell % 10 == 9 {
                c.pop_clip();
                c.leave_node();
            }
        }
    }
    if nested {
        c.pop_transform();
    }
    let list = c.finish();
    assert_eq!(
        list.len(),
        commands + if nested { 2 + commands / 25 } else { 0 }
    );
    list
}

/// Time the window render entry point on a CPU-backed WIC target, including
/// the actual damage clip, clear and EndDraw. Run with --ignored --nocapture.
#[test]
#[ignore]
fn damage_replay_timing() {
    let (mut r, _bitmap) = Renderer::new_offscreen(1200, 800).unwrap();
    for n in [1000, 10_000, 100_000] {
        let list = table(n, false);
        for (case, clip) in [
            ("full", None),
            ("caret", Some(Rect::new(376., 284., 2., 20.))),
            ("button", Some(Rect::new(360., 280., 120., 32.))),
            ("row", Some(Rect::new(0., 280., 1200., 28.))),
            ("panel", Some(Rect::new(120., 100., 400., 600.))),
        ] {
            let mut draw = || {
                r.render(Some(Color::WHITE), &list, clip, None, None)
                    .unwrap()
            };
            for _ in 0..3 {
                draw();
            }
            let mut times = [0; 11];
            for time in &mut times {
                let t = std::time::Instant::now();
                draw();
                *time = t.elapsed().as_nanos();
            }
            times.sort_unstable();
            eprintln!("damage_replay {n} {case} {} ns", times[5]);
        }
        let mut times = [0; 11];
        for time in &mut times {
            let fresh = list.clone();
            let t = std::time::Instant::now();
            r.render(
                Some(Color::WHITE),
                &fresh,
                Some(Rect::new(360., 280., 120., 32.)),
                None,
                None,
            )
            .unwrap();
            *time = t.elapsed().as_nanos();
        }
        times.sort_unstable();
        eprintln!("damage_replay {n} first {} ns", times[5]);
    }
}

// Compare the cost of building bounds and of reusing them. Keep one
// large scene entirely inside the target to expose culling overhead.
#[test]
#[ignore]
fn full_replay_timing() {
    let (mut r, _bitmap) = Renderer::new_offscreen(1200, 800).unwrap();
    let mut dense = rwg_gfx::RecordingCanvas::new(Size::new(1200., 800.));
    for i in 0..10_000 {
        let x = (i % 100) as f32 * 12.;
        let y = (i / 100) as f32 * 8.;
        dense.fill_rect(Rect::new(x, y, 11., 7.), Color::BLACK);
    }
    for (name, list) in [
        ("dense", dense.finish()),
        ("short", table(1000, false)),
        ("flat", table(100_000, false)),
        ("nested", table(100_000, true)),
    ] {
        let mut first = [0; 11];
        let mut warm = [0; 11];
        for i in 0..11 {
            let fresh = list.clone();
            for samples in [&mut first, &mut warm] {
                let t = std::time::Instant::now();
                r.render(Some(Color::WHITE), &fresh, None, None, None)
                    .unwrap();
                samples[i] = t.elapsed().as_nanos();
            }
        }
        first.sort_unstable();
        warm.sort_unstable();
        eprintln!("full_replay_ns {name} {} {}", first[5], warm[5]);
    }
}

// Include the first partial draw and the cost of updating retained commands.
// Each clipped row contains ten independently replaceable cell subtrees.
#[test]
#[ignore]
fn nested_replay_timing() {
    use rwg_gfx::DrawCmd;
    let (mut r, _bitmap) = Renderer::new_offscreen(1200, 800).unwrap();
    let clip = Some(Rect::new(360., 280., 120., 32.));
    for n in [1000, 10_000, 100_000] {
        let original = table(n, true);
        let cell = *original.spans().iter().find(|s| s.owner == 103).unwrap();
        let range = cell.start as usize..cell.end as usize;
        let mut span = cell;
        span.start = 0;
        span.end = range.len() as u32;
        let mut list = original.clone();
        for case in ["first", "warm", "splice", "scroll"] {
            let mut times = [0; 11];
            for (i, time) in times.iter_mut().enumerate() {
                if case == "first" {
                    list = original.clone();
                }
                let t = std::time::Instant::now();
                if case == "splice" {
                    list.splice_subtree(range.clone(), &original.cmds()[range.clone()], &[span]);
                } else if case == "scroll" {
                    list.set_cmd(
                        0,
                        DrawCmd::PushTransform(Affine::translate(0., -28. * i as f32)),
                    );
                }
                r.render(Some(Color::WHITE), &list, clip, None, None)
                    .unwrap();
                *time = t.elapsed().as_nanos();
            }
            times.sort_unstable();
            eprintln!("nested_replay {n} {case} {} ns", times[5]);
        }
    }
}
