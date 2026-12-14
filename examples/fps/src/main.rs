//! cargo run --release -p rwg-example-fps --features vsync -- both uncapped 100 6
//! Compare the same mutations on the same renderer. No JSX or per-frame queries.

use rwg::{Diagnostic, DiagnosticLevel, Document, FramePacing, Window};
use std::{
    fmt::Write,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Driver {
    Native,
    Js,
}

impl std::fmt::Display for Driver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Native => "Native",
            Self::Js => "JS",
        })
    }
}

fn page(driver: Driver, count: usize) -> String {
    let mut dots = String::new();
    for i in 0..count {
        let color = ["a", "b", "c", "d"][i % 4];
        write!(dots, "<div class='dot {color}'></div>").unwrap();
    }
    include_str!("page.html")
        .replace("DRIVER", &format!("{driver} / {count} particles"))
        .replace("DOTS", &dots)
}

fn animate(doc: &mut Document, driver: Driver) -> Result<(), String> {
    match driver {
        Driver::Native => {
            let dots = doc.query_all(".dot");
            let mut origin = None;
            let mut style = String::with_capacity(48);
            doc.animate(move |doc, now| {
                let t = (now - *origin.get_or_insert(now)) / 1000.;
                for (i, &node) in dots.iter().enumerate() {
                    let phase = i as f64 * 2.4 + t * (1. + (i % 7) as f64 * 0.15);
                    let x = 332 + ((80 + i * 43 % 234) as f64 * phase.cos()).round() as i32;
                    let y = 166 + ((36 + i * 29 % 114) as f64 * (phase * 2.).sin()).round() as i32;
                    style.clear();
                    write!(style, "transform:translate({x}px,{y}px)").unwrap();
                    doc.set_attribute(node, rwg::ident::STYLE, &style);
                }
                true
            });
        }
        Driver::Js => {
            doc.eval_script(include_str!("animate.js"))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Meter {
    last: Option<Instant>,
    elapsed: Duration,
    samples: Vec<Duration>,
    left: usize,
    span: Duration,
    peak: f64,
}

impl Meter {
    fn record(&mut self, now: Instant) {
        let Some(last) = self.last.replace(now) else {
            return;
        };
        let dt = now - last;
        self.elapsed += dt;
        self.samples.push(dt);
        self.span += dt;
        // The shortest suffix spanning at least a second. Count whole
        // intervals and divide by their actual duration, even on a slow GPU.
        while self.span - self.samples[self.left] >= Duration::from_secs(1) {
            self.span -= self.samples[self.left];
            self.left += 1;
        }
        if self.span >= Duration::from_secs(1) {
            self.peak = self
                .peak
                .max((self.samples.len() - self.left) as f64 / self.span.as_secs_f64());
        }
    }

    fn recent(&self) -> Option<f64> {
        let tail = &self.samples[self.samples.len().saturating_sub(16)..];
        let seconds = tail.iter().sum::<Duration>().as_secs_f64();
        (seconds > 0.).then(|| tail.len() as f64 / seconds)
    }

    fn report(&mut self, driver: Driver, mode: FramePacing, count: usize) {
        self.samples.sort_unstable();
        let n = self.samples.len();
        let avg = n as f64 / self.elapsed.as_secs_f64();
        let p95 = self.samples[(95 * n).div_ceil(100) - 1].as_secs_f64() * 1000.;
        println!(
            r#"{{"driver":"{driver}","pacing":"{mode:?}","items":{count},"frames":{n},"seconds":{:.3},"avg_fps":{avg:.2},"max_fps_1s":{:.2},"p95_ms":{p95:.3}}}"#,
            self.elapsed.as_secs_f64(),
            self.peak
        );
    }
}

fn fail(message: impl Into<String>) -> ! {
    rwg::diagnostics().emit(Diagnostic::new(
        DiagnosticLevel::Error,
        "example.fps",
        message,
    ));
    std::process::exit(1)
}

fn run(
    window: Window,
    doc: &mut Document,
    driver: Driver,
    count: usize,
    duration: Duration,
    both: bool,
) {
    doc.set_title(&format!("{driver} / warmup"));
    if let Err(e) = animate(doc, driver) {
        fail(e);
    }
    let mut meter = Meter::default();
    let mut start = None;
    let mut updated = Instant::now();
    let mut finished = false;
    doc.on_frame_rendered(move |mode| {
        if finished {
            return;
        }
        let now = Instant::now();
        if now - *start.get_or_insert(now) < Duration::from_secs(1) {
            return;
        }
        meter.record(now);
        if meter.elapsed >= duration {
            finished = true;
            meter.report(driver, mode, count);
            if both {
                window.post(move |doc| {
                    doc.load_html(&page(Driver::Js, count));
                    run(window, doc, Driver::Js, count, duration, false);
                });
            } else {
                window.close();
            }
        } else if now - updated >= Duration::from_millis(250)
            && let Some(fps) = meter.recent()
        {
            updated = now;
            window.set_title(format!("{driver} / {mode:?} / {fps:.1} FPS"));
        }
    });
}

fn main() {
    let mut args = std::env::args().skip(1);
    let usage = "fps [both|native|js] [uncapped|vsync|timer] [items: 1..10000] [seconds: 1..600]";
    let (driver, both) = match args.next().as_deref().unwrap_or("both") {
        "both" => (Driver::Native, true),
        "native" => (Driver::Native, false),
        "js" => (Driver::Js, false),
        _ => fail(usage),
    };
    let mode = match args.next().as_deref().unwrap_or("uncapped") {
        "uncapped" => FramePacing::Uncapped,
        "vsync" => FramePacing::Vsync,
        "timer" => FramePacing::Timer,
        _ => fail(usage),
    };
    let count = args.next().as_deref().unwrap_or("100").parse().unwrap_or(0);
    let seconds = args.next().as_deref().unwrap_or("6").parse().unwrap_or(0);
    if args.next().is_some() || !(1..=10000).contains(&count) || !(1..=600).contains(&seconds) {
        fail(usage);
    }
    Window::builder()
        .title("rwg FPS / warmup")
        .frame_pacing(mode)
        .html(page(driver, count))
        .on_ready(move |w, d| run(w, d, driver, count, Duration::from_secs(seconds), both))
        .open();
    if let Err(e) = rwg::run() {
        fail(format!("{e:?}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peak_requires_a_full_window_and_ignores_startup() {
        let mut m = Meter::default();
        let t = Instant::now();
        m.record(t);
        assert!(m.recent().is_none());
        for i in 1..100 {
            m.record(t + Duration::from_millis(i * 10));
        }
        assert_eq!(m.peak, 0.);
        m.record(t + Duration::from_secs(1));
        m.record(t + Duration::from_secs(2));
        assert_eq!(m.peak, 100.);
        assert!(m.recent().unwrap() < 16.);
    }

    #[test]
    fn same_mutations_and_pixels() {
        let mut docs = [Driver::Native, Driver::Js].map(|driver| {
            let mut d = Document::new();
            d.set_viewport(rwg::Size::new(720., 440.));
            d.load_html(&page(driver, 100));
            animate(&mut d, driver).unwrap();
            d
        });
        for ms in [0., 16., 275., 720.] {
            for doc in &mut docs {
                doc.set_animation_time(ms);
                assert!(doc.pump(&mut rwg::CrudeText));
                assert!(doc.animating());
            }
            let styles = docs.each_ref().map(|d| {
                d.query_all(".dot")
                    .into_iter()
                    .map(|n| {
                        d.dom()
                            .get_attribute(n, rwg::ident::STYLE)
                            .unwrap()
                            .to_string()
                    })
                    .collect::<Vec<_>>()
            });
            assert_eq!(styles[0].len(), 100);
            assert_eq!(styles[0], styles[1]);
        }
        #[cfg(windows)]
        {
            let images = docs
                .each_ref()
                .map(|doc| rwg::win::snapshot(doc, doc.viewport(), 1.).unwrap());
            assert!(images[0].rgba[0] < 30, "dark page behind the title");
            assert!(images[0].rgba[720 * 80 * 4..] == images[1].rgba[720 * 80 * 4..]);
            assert!(
                images[0].rgba[720 * 80 * 4..]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[0] > 80 && p[1] > 120)
                    .count()
                    > 2000
            );
        }
    }
}
