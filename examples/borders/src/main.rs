//! cargo run -p rwg-example-borders -- [--dark] [--snapshot] [--measure]

fn main() {
    if std::env::args().any(|arg| arg == "--measure") {
        measure();
        return;
    }
    let dark = std::env::args().any(|arg| arg == "--dark");
    if std::env::args().any(|arg| arg == "--snapshot") {
        snapshots();
        return;
    }
    let size = rwg_example_borders::SIZE;
    rwg::Window::builder()
        .title("rwg - CSS borders")
        .size(size.w, size.h)
        .html(rwg_example_borders::page_for_theme(dark))
        .open();
    rwg::run().unwrap();
}

fn measure() {
    use rwg_gfx::{BorderSpec, BorderStyle, Corners, RecordingCanvas, paint_styled_border};
    use std::hint::black_box;
    use std::time::Instant;
    println!(
        "BorderSpec={} bytes; shared geometry + recording, 400x160 DIP, radius 10",
        std::mem::size_of::<BorderSpec>()
    );
    for style in [
        BorderStyle::Solid,
        BorderStyle::Dashed,
        BorderStyle::Dotted,
        BorderStyle::Double,
        BorderStyle::Groove,
        BorderStyle::Ridge,
        BorderStyle::Inset,
        BorderStyle::Outset,
    ] {
        for width in [1.0, 2.0, 6.0] {
            let spec = BorderSpec {
                widths: rwg::Edges::all(width),
                color_top: rwg::Color::BLACK,
                color_right: rwg::Color::BLACK,
                color_bottom: rwg::Color::BLACK,
                color_left: rwg::Color::BLACK,
                styles: [style; 4],
            };
            let mut times = Vec::new();
            for _ in 0..9 {
                let start = Instant::now();
                for _ in 0..100 {
                    let mut c = RecordingCanvas::new(rwg_example_borders::SIZE);
                    black_box(paint_styled_border(
                        &mut c,
                        rwg::Rect::new(0.0, 0.0, 400.0, 160.0),
                        Corners::uniform(10.0),
                        black_box(&spec),
                    ));
                    black_box(c.finish());
                }
                times.push(start.elapsed().as_nanos() as f64 / 100.0 / 1000.0);
            }
            times.sort_by(f64::total_cmp);
            println!("{style:?} {width}px: {:.3} us/border", times[4]);
        }
    }
}

#[cfg(windows)]
fn snapshots() {
    std::fs::create_dir_all("target/shots").unwrap();
    for dark in [false, true] {
        let mut doc = rwg::Document::new();
        doc.set_viewport(rwg_example_borders::SIZE);
        doc.set_dark_mode(dark);
        doc.load_html(&rwg_example_borders::page());
        let mut text = rwg_text::default_engine();
        for _ in 0..4 {
            doc.pump(text.as_mut());
        }
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let shot = rwg::win::snapshot(&doc, rwg_example_borders::SIZE, scale).unwrap();
            let theme = if dark { "dark" } else { "light" };
            let path = format!(
                "target/shots/borders-{theme}-{}.png",
                (scale * 100.0) as u32
            );
            image::save_buffer(
                &path,
                &shot.rgba,
                shot.width,
                shot.height,
                image::ColorType::Rgba8,
            )
            .unwrap();
            println!("{path}");
        }
    }
}

#[cfg(not(windows))]
fn snapshots() {
    eprintln!("This gallery's snapshot command currently targets Windows.");
}
