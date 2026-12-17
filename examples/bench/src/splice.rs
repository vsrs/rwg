//! Isolate display-list splicing. The caller already knows the command range.
use super::{Sample, bench_op};
use rwg::gfx::{Canvas, DisplayList, RecordingCanvas};
use rwg::{Color, Rect, Size};

fn record(first: usize, count: usize, color: Color, extra: bool) -> DisplayList {
    let mut canvas = RecordingCanvas::new(Size::new(1000., 1000.));
    for i in first..first + count {
        canvas.enter_node(i as u64);
        let rect = Rect::new((i % 1000) as f32, (i / 1000) as f32, 1., 1.);
        canvas.fill_rect(rect, color);
        if extra {
            canvas.fill_rect(rect, Color::WHITE);
        }
        canvas.leave_node();
    }
    canvas.finish()
}

pub(super) fn run() -> Vec<Sample> {
    let mut samples = Vec::new();
    for n in [1000, 10_000, 100_000] {
        let mut list = record(0, n, Color::WHITE, false);
        assert_eq!(list.len(), n);
        for (at, same, resize) in [
            (0, "splice_first", "resize_first"),
            (n / 2, "splice_middle", "resize_middle"),
            (n - 1, "splice_last", "resize_last"),
        ] {
            let original = record(at, 1, Color::WHITE, false);
            for (name, grow) in [(same, false), (resize, true)] {
                let changed = record(at, 1, Color::BLACK, grow);
                let mut active = false;
                let iters = if grow {
                    20_000_000 / n
                } else {
                    200_000_000 / n
                };
                samples.push(bench_op(n, name, iters, || {
                    let (old, new) = if active {
                        (&changed, &original)
                    } else {
                        (&original, &changed)
                    };
                    list.splice_subtree(at..at + old.len(), new.cmds(), new.spans());
                    std::hint::black_box(&list);
                    active = !active;
                }));
                assert!(!active);
                assert_eq!(list.len(), n);
                assert_eq!(list.spans().len(), n);
                assert_eq!(list.spans()[at].start as usize, at);
            }
        }
    }
    samples
}
