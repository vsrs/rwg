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
