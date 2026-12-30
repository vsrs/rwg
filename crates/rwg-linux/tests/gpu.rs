#[cfg(not(target_os = "linux"))]
fn main() {}
#[cfg(target_os = "linux")]
fn main() -> Result<(), String> {
    linux::run()
}
#[cfg(target_os = "linux")]
mod linux {
    use rwg_css::properties::ComputedStyle;
    use rwg_geom::Point;
    use rwg_geom::Rect;
    use rwg_gfx::Corners;
    use rwg_layout::TextShaper;
    use rwg_linux::Surface;
    use rwg_linux_text::Text;
    use rwg_value::Color;

    pub fn run() -> Result<(), String> {
        if std::env::var_os("RWG_LIVE_X11").is_none() {
            return Ok(());
        }
        let mut surface = Surface::open("rwg smoke", 128, 96, 1.)?;
        surface.draw(|r| {
            let driver = r.driver();
            eprintln!("{driver}");
            let software = std::env::var("LIBGL_ALWAYS_SOFTWARE").as_deref() == Ok("1");
            if software {
                assert!(driver.to_lowercase().contains("llvmpipe"));
            }
            let white = Color::rgb(255, 255, 255);
            let rc = Rect::new(8.25, 9.25, 10., 15.);
            for (w, h, scale) in [(128, 96, 1.), (128, 96, 1.5), (247, 175, 2.)] {
                r.resize(w, h, scale)?;
                r.paint(Some(Rect::ZERO), white, |c, _| {
                    c.rect(rc, Corners::ZERO, Color::rgb(255, 0, 0), 0.)
                })?;
                let before = r.pixels()?;
                assert_eq!(before.len(), w as usize * h as usize * 4);
                let draw = |c: &mut rwg_gl::Renderer, _| {
                    c.rect(rc, Corners::ZERO, Color::rgb(0, 0, 255), 0.)
                };
                let s = r.paint(Some(rc), white, draw)?;
                assert_eq!(s.draws, 1);
                assert_eq!(s.bytes, 44);
                assert_eq!(r.storage(), (0, false));
                let partial = r.pixels()?;
                assert_ne!(before, partial);
                r.paint(None, white, draw)?;
                assert_eq!(partial, r.pixels()?);
                r.paint(Some(Rect::ZERO), white, |_, _| panic!("empty damage"))?;
            }
            r.resize(0, 0, 1.)?;
            assert!(r.pixels()?.is_empty());
            r.resize(64, 32, 1.)?;
            r.paint(None, white, |_, _| {})?;
            assert!(r.pixels()?.iter().all(|&b| b == 255));
            r.resize(480, 100, 1.5)?;
            r.set_fonts(Box::<Text>::default());
            let mut text = Text::default();
            let mut previous = Vec::new();
            for label in ["Hello", "Привет, мир!", "Привет, мир! 42"] {
                let runs = text.shape(label, &ComputedStyle::initial()).runs;
                let draw = |c: &mut rwg_gl::Renderer, _| {
                    c.glyphs(Point::new(8., 30.), &runs, Color::rgb(10, 30, 50))
                };
                let stats = r.paint(None, white, draw)?;
                assert!(stats.uploads > 0);
                let frame = r.pixels()?;
                assert!(frame.iter().any(|&v| v < 150));
                assert_ne!(previous, frame);
                assert_eq!(r.paint(None, white, draw)?.uploads, 0);
                assert_eq!(r.pixels()?, frame);
                previous = frame;
            }
            assert_eq!(r.storage(), (256, false));
            // Eviction must flush outstanding instances before retiring a page.
            let mut runs = text
                .shape("ABCDEFGHIJKLMNO", &ComputedStyle::initial())
                .runs;
            for run in &mut runs {
                run.em = 120.;
            }
            let draw = |g: &mut rwg_gl::Renderer, _| {
                g.glyphs(Point::new(1., 60.), &runs, Color::rgb(0, 0, 0))
            };
            r.paint(None, white, draw)?;
            assert!(r.storage().0 > 256);
            let first = r.pixels()?;
            r.paint(None, white, draw)?;
            assert!(first == r.pixels()?);
            path_coverage(r)?;
            shadow_profile(r)?;
            large_boxes(r)?;
            effects(r)?;
            opacity_layers(r)
        })
    }

    fn path_coverage(r: &mut rwg_gl::Renderer) -> Result<(), String> {
        use rwg_gfx::*;
        let white = Color::rgb(255, 255, 255);
        r.resize(600, 180, 1.5)?;
        let triangle = Path::polyline(&[
            Point::new(0., 0.),
            Point::new(400., 0.),
            Point::new(0., 120.),
        ]);
        let draw = |g: &mut rwg_gl::Renderer, _| {
            g.push_opacity(0.5);
            g.push_clip_rect(Rect::new(1., 1., 398., 118.), Corners::uniform(10.));
            g.fill_path(&triangle, FillRule::NonZero, Color::rgb(0, 0, 0));
            g.pop_clip();
            g.pop_opacity();
        };
        let stats = r.paint(None, white, draw)?;
        // A single mesh upload shared by three tiles. Each tile also
        // uploads one composite quad, plus two clip draws and one layer.
        assert_eq!(stats.bytes, 7 * 44);
        let first = r.pixels()?;
        let pixel = |x: usize, y: usize| first[4 * (y * 600 + x)];
        assert_eq!(pixel(2, 2), 255);
        for x in [255, 256, 511, 512] {
            assert_eq!(pixel(x, 12), 127);
            // The oblique edge crosses y=180-0.3*x in device pixels.
            // Count the four covered subpixels independently. Some columns
            // have an edge exactly between the last and first sample rows.
            for y in 12..175 {
                let mut covered = 0;
                for dx in [1, 3] {
                    for dy in [1, 3] {
                        covered += i32::from(3 * (4 * x + dx) + 10 * (4 * y + dy) < 4 * 1800);
                    }
                }
                let expected = 255 - 32 * covered;
                assert!(
                    (i32::from(pixel(x, y)) - expected).abs() <= 1,
                    "({x},{y}) got {} expected {expected}",
                    pixel(x, y)
                );
            }
        }
        r.paint(Some(Rect::new(161., 3., 199., 78.)), white, draw)?;
        assert!(first == r.pixels()?, "partial path coverage across tiles");
        Ok(())
    }

    fn shadow_profile(r: &mut rwg_gl::Renderer) -> Result<(), String> {
        use rwg_gfx::Canvas;
        r.resize(96, 96, 1.)?;
        r.paint(None, Color::rgb(255, 255, 255), |g, _| {
            g.box_shadow(
                Rect::new(12.5, 12.5, 40., 40.),
                Corners::ZERO,
                Color::rgb(0, 0, 0),
                Point::new(10., 10.),
                8.,
                0.,
                false,
            );
        })?;
        let pixels = r.pixels()?;
        let red = |x: usize, y: usize| pixels[4 * (96 * y + x)];
        // Half the kernel is inside at the edge, a quarter at a corner,
        // and about 16 percent one sigma beyond the edge.
        assert!((125..=130).contains(&red(62, 42)));
        assert!((189..=194).contains(&red(62, 62)));
        assert!(
            (212..=217).contains(&red(66, 42)),
            "one sigma: {}",
            red(66, 42)
        );
        assert_eq!(red(40, 40), 255);
        Ok(())
    }

    // Small damage tiles force the unsplit shader path. Compare every
    // pixel, including the seam with the opaque or transparent interior.
    fn large_boxes(r: &mut rwg_gl::Renderer) -> Result<(), String> {
        use rwg_gfx::Canvas;
        r.resize(768, 576, 1.5)?;
        let bg = Color::rgb(233, 239, 251);
        for pass in 0..3 {
            let draw = |g: &mut rwg_gl::Renderer, _: Rect| {
                g.push_transform(rwg_geom::Affine::translate(-3.75, 0.125));
                let b = Rect::new(27.5, 23.25, 460., 328.);
                let k = Corners {
                    tl: 16.,
                    tr: 3.,
                    br: 28.,
                    bl: 0.,
                };
                let ink = Color::rgba(30, 70, 90, 180);
                g.box_shadow(b, k, ink, Point::new(6., -4.), 9., 3., false);
                if pass != 0 {
                    if pass == 2 {
                        g.push_clip_rect(b, Corners::uniform(54.));
                    }
                    g.rect(b, k, Color::rgb(129, 117, 1), 0.);
                    if pass == 2 {
                        g.pop_clip();
                    }
                }
                g.rect(b, k, ink, 2.75);
                g.pop_transform();
            };
            r.paint(None, bg, draw)?;
            let full = r.pixels()?;
            for y in 0..3 {
                for x in 0..4 {
                    let tile = Rect::new((128 * x) as f32, (128 * y) as f32, 128., 128.);
                    r.paint(Some(tile), bg, draw)?;
                }
            }
            let tiled = r.pixels()?;
            assert!(full == tiled, "large box differs in pass {pass}");
        }
        Ok(())
    }

    fn opacity_layers(r: &mut rwg_gl::Renderer) -> Result<(), String> {
        use rwg_geom::Affine;
        use rwg_gfx::*;
        let white = Color::rgb(255, 255, 255);
        let red = Color::rgb(255, 0, 0);
        let blue = Color::rgb(0, 0, 255);
        r.resize(150, 90, 1.5)?;
        let draw = |g: &mut rwg_gl::Renderer, _| {
            // Reuse a target first in a narrow clip, then across the
            // window. No stale pixels may show between the two islands.
            g.push_opacity(0.5);
            g.push_clip_rect(Rect::new(0., 0., 20., 20.), Corners::uniform(4.));
            g.fill_rect(Rect::new(0., 0., 80., 30.), red);
            g.pop_clip();
            g.pop_opacity();
            g.push_opacity(0.5);
            g.push_transform(Affine::translate(5.25, 30.25));
            g.fill_rect(Rect::new(0., 0., 10., 10.), red);
            g.push_opacity(0.5);
            g.fill_rect(Rect::new(70., 0., 10., 10.), blue);
            g.pop_opacity();
            g.pop_transform();
            g.pop_opacity();
            g.push_opacity(0.5);
            g.fill_path(
                &Path::polyline(&[
                    Point::new(70., 5.),
                    Point::new(90., 5.),
                    Point::new(70., 25.),
                ]),
                FillRule::NonZero,
                blue,
            );
            g.pop_opacity();
        };
        // Seed the scratch texture with ink between the islands.
        r.paint(None, white, |g, _| {
            g.push_opacity(0.5);
            g.fill_rect(Rect::new(40., 30., 10., 10.), red);
            g.pop_opacity();
        })?;
        r.paint(None, white, draw)?;
        let pixels = r.pixels()?;
        let pixel = |x: usize, y: usize| &pixels[4 * (150 * y + x)..][..3];
        assert_eq!(pixel(15, 15), [255, 127, 127]);
        assert_eq!(pixel(15, 52), [255, 127, 127]);
        assert_eq!(pixel(67, 52), [255, 255, 255]);
        assert_eq!(pixel(120, 52), [191, 191, 255]);
        assert_eq!(pixel(112, 15), [127, 127, 255]);
        for area in [Rect::new(2., 2., 12., 12.), Rect::new(5., 25., 77., 15.)] {
            r.paint(Some(area), white, draw)?;
            assert!(pixels == r.pixels()?, "retained layer pixels at {area:?}");
        }
        let empty = r.paint(None, white, |g, _| {
            g.push_opacity(0.5);
            g.fill_rect(Rect::new(110., 0., 10., 10.), red);
            g.pop_opacity();
        })?;
        assert_eq!(empty.draws, 0);
        assert!(r.pixels()?.iter().all(|&b| b == 255));
        Ok(())
    }

    fn effects(r: &mut rwg_gl::Renderer) -> Result<(), String> {
        use rwg_geom::{Affine, Size};
        use rwg_gfx::*;
        use std::sync::Arc;
        r.resize(180, 120, 1.)?;
        let white = Color::rgb(255, 255, 255);
        let red = Color::rgb(255, 0, 0);
        let blue = Color::rgb(0, 0, 255);
        let stats = r.paint(None, white, |g, _| {
            g.fill_rect(Rect::new(0., 0., 20., 20.), red);
            g.push_clip_rect(Rect::new(30., 30., 5., 5.), Corners::ZERO);
            g.fill_rect(Rect::new(0., 0., 20., 20.), blue);
            g.pop_clip();
            g.push_transform(Affine::translate(25., 0.));
            g.fill_rect(Rect::new(0., 0., 20., 20.), blue);
            g.pop_transform();
        })?;
        assert_eq!((stats.draws, stats.quads), (1, 2));
        let pixels = r.pixels()?;
        assert_eq!(&pixels[..3], &[255, 0, 0]);
        assert_eq!(&pixels[25 * 4..][..3], &[0, 0, 255]);
        r.paint(None, white, |g, _| {
            g.push_transform(
                Affine::rotate(std::f32::consts::FRAC_PI_2).then(Affine::translate(40., 40.)),
            );
            g.fill_rect(Rect::new(0., 0., 20., 10.), red);
            g.pop_transform();
        })?;
        let pixels = r.pixels()?;
        let pixel = |x: usize, y: usize| &pixels[4 * (180 * y + x)..][..3];
        assert_eq!(pixel(35, 55), [255, 0, 0]);
        assert_eq!(pixel(45, 25), [255, 255, 255]);
        let mut c = RecordingCanvas::new(Size::new(180., 120.));
        let a = Rect::new(10., 10., 60., 50.);
        c.push_clip_rect(a, Corners::uniform(16.));
        c.push_opacity(0.5);
        c.fill_rect(a, red);
        c.fill_rect(Rect::new(30., 5., 70., 70.), blue);
        c.pop_opacity();
        c.pop_clip();
        c.push_transform(Affine::translate(80., 10.));
        let stops = vec![
            GradientStop {
                offset: 0.,
                color: red,
            },
            GradientStop {
                offset: 1.,
                color: blue,
            },
        ];
        c.fill_gradient(
            Rect::new(0., 0., 80., 25.),
            Corners::uniform(10.),
            &Gradient::Linear {
                angle_deg: 90.,
                corner: None,
                stops: stops.clone(),
            },
        );
        c.fill_gradient(
            Rect::new(0., 30., 80., 25.),
            Corners::ZERO,
            &Gradient::Radial(Box::new(Radial::new(stops))),
        );
        c.pop_transform();
        c.draw_image(
            Rect::new(10., 75., 30., 30.),
            ImageHandle(Arc::new(DecodedImage {
                width: 1,
                height: 1,
                rgba: vec![0, 255, 0, 255],
            })),
            1.,
            false,
        );
        c.push_transform(Affine::scale(2., 2.));
        c.fill_path(
            &Path::polyline(&[
                Point::new(25., 40.),
                Point::new(45., 40.),
                Point::new(25., 55.),
            ]),
            FillRule::NonZero,
            red,
        );
        c.pop_transform();
        // SVG endpoint arcs must survive conversion to cubic Beziers and
        // tessellation. Exercise a closed path with no image decoder involved.
        let mut disc = PathBuilder::new();
        disc.move_to(Point::new(149., 92.))
            .arc_to(10., 10., 0., false, true, Point::new(169., 92.))
            .arc_to(10., 10., 0., false, true, Point::new(149., 92.))
            .close();
        c.fill_path(&disc.build(), FillRule::NonZero, blue);
        c.box_shadow(
            Rect::new(110., 80., 25., 20.),
            Corners::uniform(3.),
            blue,
            Point::new(5., 5.),
            4.,
            1.,
            false,
        );
        let list = c.finish();
        let first = r.replay(&list, None, white)?;
        assert!(r.storage().1);
        assert!(first.uploads > 0);
        let p = r.pixels()?;
        let pixel = |x: usize, y: usize| &p[4 * (180 * y + x)..][..3];
        assert_eq!(pixel(11, 11), [255, 255, 255]);
        assert_eq!(pixel(20, 30), [255, 127, 127]);
        assert_eq!(pixel(50, 30), [127, 127, 255]);
        assert_eq!(pixel(75, 30), [255, 255, 255]);
        assert_eq!(pixel(80, 10), [255, 255, 255]);
        assert!(pixel(83, 20)[0] > 225 && pixel(155, 20)[2] > 225);
        assert!(pixel(120, 52)[0] > 225 && pixel(81, 41)[2] > 200);
        assert_eq!(pixel(18, 88), [0, 255, 0]);
        assert_eq!(pixel(55, 85), [255, 0, 0]);
        assert_eq!(pixel(159, 92), [0, 0, 255]);
        assert_eq!(pixel(168, 101), [255, 255, 255]);
        assert!(pixel(137, 90)[0] < 210);
        assert_eq!(pixel(125, 90), [255, 255, 255]);
        let warm = r.replay(&list, Some(Rect::new(12., 12., 130., 90.)), white)?;
        assert_eq!(warm.uploads, 0);
        assert!(p == r.pixels()?, "partial effects repaint");
        Ok(())
    }
}
