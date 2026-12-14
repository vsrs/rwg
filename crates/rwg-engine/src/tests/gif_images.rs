//! Real resource loading, retained painting and timer deadlines for GIFs.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::*;
use rwg_resources::{AppAssets, AppSchemeHandler, Response};

struct Assets(Vec<u8>);

impl AppAssets for Assets {
    fn get(&self, _: &str) -> Option<Response> {
        Some(Response::new(self.0.clone(), Some("image/gif".to_owned())))
    }
}

pub(super) fn gif(repeat: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut bytes, 1, 1, &[255, 0, 0, 0, 0, 255]).unwrap();
        if repeat {
            encoder.set_repeat(gif::Repeat::Infinite).unwrap();
        }
        for (pixel, delay) in [(0, 5), (1, 7)] {
            encoder
                .write_frame(&gif::Frame {
                    width: 1,
                    height: 1,
                    delay,
                    buffer: Cow::Owned(vec![pixel]),
                    ..Default::default()
                })
                .unwrap();
        }
    }
    bytes
}

fn images(doc: &Document) -> Vec<rwg_gfx::ImageHandle> {
    doc.display_list()
        .iter()
        .filter_map(|command| match command {
            DrawCmd::Image { image, .. } | DrawCmd::BackgroundImage { image, .. } => {
                Some(image.clone())
            }
            _ => None,
        })
        .collect()
}

fn document(now: f64) -> Document {
    let mut doc = Document::new();
    doc.set_animation_time(now);
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html("<style>body{margin:0} img,#background{width:32px;height:16px} #background{background-image:url(app:///test.gif)}</style><div id=container><img src='app:///test.gif'><div id=background></div></div>");
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        doc.pump(&mut m());
        if images(&doc).len() == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "GIF did not load");
        std::thread::sleep(Duration::from_millis(1));
    }
    doc
}

#[cfg(feature = "animated-gif")]
#[test]
fn img_and_background_follow_frame_delays_without_layout() {
    crate::host::register_scheme(AppSchemeHandler::new(Assets(gif(true))));
    let mut doc = document(0.0);
    let first = images(&doc)[0].clone();
    assert_eq!(first.0.rgba, [255, 0, 0, 255]);
    assert!(!doc.needs_pump());
    assert!(!doc.animating());
    assert_eq!(doc.next_timer_in(), Some(50.0));

    doc.set_animation_time(49.0);
    assert!(!doc.pump(&mut m()));
    assert_eq!(doc.next_timer_in(), Some(1.0));
    doc.set_animation_time(50.0);
    assert!(doc.animating());
    let frame = doc.pump_timed(&mut m());
    assert!(frame.changed);
    assert_eq!(frame.layout, Duration::ZERO);
    assert_eq!(frame.restyle, Duration::ZERO);
    assert_eq!(frame.damage, Some(Rect::new(0.0, 0.0, 32.0, 32.0)));
    let second = images(&doc);
    assert!(second.iter().all(|image| image.0.rgba == [0, 0, 255, 255]));
    assert!(Arc::ptr_eq(&second[0].0, &second[1].0));
    assert_eq!(doc.next_timer_in(), Some(70.0));
    doc.set_animation_time(120.0);
    assert!(doc.pump(&mut m()));
    assert!(Arc::ptr_eq(&first.0, &images(&doc)[0].0));

    // Skipping a whole loop finds the same pixels and must not busy-loop.
    doc.set_animation_time(240.0);
    assert!(!doc.pump(&mut m()));
    assert!(!doc.needs_pump());
    assert_eq!(doc.next_timer_in(), Some(50.0));
    doc.set_animation_time(50.0);
    doc.pump(&mut m());
    doc.set_animation_time(0.0);
    assert!(doc.pump(&mut m()));
    assert_eq!(images(&doc)[0].0.rgba, [255, 0, 0, 255]);
}

#[cfg(feature = "animated-gif")]
#[test]
fn finite_gif_stops_on_last_frame_and_document_reload_drops_timers() {
    crate::host::register_scheme(AppSchemeHandler::new(Assets(gif(false))));
    let mut doc = document(0.0);
    doc.set_animation_time(50.0);
    assert!(doc.pump(&mut m()));
    assert_eq!(images(&doc)[0].0.rgba, [0, 0, 255, 255]);
    assert_eq!(doc.next_timer_in(), None);
    assert!(!doc.animating());
    doc.set_animation_time(10000.0);
    assert!(!doc.pump(&mut m()));
    doc.load_html("<p>another page</p>");
    doc.pump(&mut m());
    assert_eq!(doc.next_timer_in(), None);
}

#[cfg(feature = "animated-gif")]
#[test]
fn hidden_and_removed_images_stop_waking_the_document() {
    crate::host::register_scheme(AppSchemeHandler::new(Assets(gif(true))));
    let mut doc = document(0.0);
    let container = doc.query("#container").unwrap();
    doc.set_attribute(container, "style", "display:none");
    doc.pump(&mut m());
    assert!(images(&doc).is_empty());
    assert_eq!(doc.next_timer_in(), None);
    doc.set_animation_time(1000.0);
    doc.set_attribute(container, "style", "display:block");
    doc.pump(&mut m());
    assert_eq!(images(&doc)[0].0.rgba, [255, 0, 0, 255]);
    assert_eq!(doc.next_timer_in(), Some(50.0));
    doc.set_inner_html(container, "");
    doc.pump(&mut m());
    assert_eq!(doc.next_timer_in(), None);
    assert!(!doc.animating());
}

#[cfg(feature = "animated-gif")]
#[test]
fn shared_frames_have_independent_document_timelines() {
    crate::host::register_scheme(AppSchemeHandler::new(Assets(gif(true))));
    let mut first = document(0.0);
    let red = images(&first)[0].clone();
    first.set_animation_time(50.0);
    first.pump(&mut m());
    let mut second = document(500.0);
    assert!(Arc::ptr_eq(&red.0, &images(&second)[0].0));
    assert_eq!(images(&first)[0].0.rgba, [0, 0, 255, 255]);
    assert_eq!(second.next_timer_in(), Some(50.0));
    second.set_animation_time(550.0);
    second.pump(&mut m());
    assert_eq!(images(&second)[0].0.rgba, [0, 0, 255, 255]);
}

#[cfg(feature = "animated-gif")]
#[test]
fn image_frames_keep_unrelated_commands_and_refresh_slots_after_page_changes() {
    crate::host::register_scheme(AppSchemeHandler::new(Assets(gif(true))));
    let mut doc = document(0.0);
    let container = doc.query("#container").unwrap();
    doc.set_attribute(
        container,
        "style",
        "transform:translate(10px,20px);opacity:0.7",
    );
    doc.set_inner_html(
        container,
        "<p>Unrelated text</p><img src='app:///test.gif'><div id=background></div>",
    );
    doc.pump(&mut m());
    let before = doc.display_list().clone();
    let mut expected = Rect::ZERO;
    before.visit_images(|_, _, damage| expected = expected.union(damage.unwrap()));
    doc.set_animation_time(50.0);
    let frame = doc.pump_timed(&mut m());
    assert!(frame.changed);
    assert_eq!(frame.damage, Some(expected));
    assert_eq!(before.spans(), doc.display_list().spans());
    for (old, new) in before.iter().zip(doc.display_list().iter()) {
        assert_eq!(
            old.is_background(),
            new.is_background(),
            "animation must retain authored background roles"
        );
        match (old, new) {
            (
                DrawCmd::Image { image: a, .. } | DrawCmd::BackgroundImage { image: a, .. },
                DrawCmd::Image { image: b, .. } | DrawCmd::BackgroundImage { image: b, .. },
            ) => {
                assert!(!Arc::ptr_eq(&a.0, &b.0));
            }
            _ => assert_eq!(old, new, "unrelated paint must remain unchanged"),
        }
    }
    // DOM surgery at the same time as a deadline shifts command indices.
    doc.set_animation_time(120.0);
    doc.set_inner_html(
        container,
        "<p>New content before the image</p><p>Another line</p><img src='app:///test.gif'>",
    );
    assert!(doc.pump(&mut m()));
    assert_eq!(images(&doc).len(), 1);
    assert_eq!(images(&doc)[0].0.rgba, [255, 0, 0, 255]);
    doc.set_animation_time(170.0);
    assert!(doc.pump(&mut m()));
    assert_eq!(images(&doc)[0].0.rgba, [0, 0, 255, 255]);
}

#[cfg(feature = "animated-gif")]
#[test]
fn image_frames_refresh_clipped_damage_after_scrolling() {
    crate::host::register_scheme(AppSchemeHandler::new(Assets(gif(true))));
    let mut doc = document(0.0);
    let container = doc.query("#container").unwrap();
    doc.set_attribute(container, "style", "width:20px;height:10px;overflow:hidden");
    doc.pump(&mut m());
    doc.set_animation_time(50.0);
    assert_eq!(
        doc.pump_timed(&mut m()).damage,
        Some(Rect::new(0.0, 0.0, 20.0, 10.0))
    );
    doc.scroll_to(container, 0.0, 5.0, false);
    doc.pump(&mut m());
    doc.set_animation_time(120.0);
    assert_eq!(
        doc.pump_timed(&mut m()).damage,
        Some(Rect::new(0.0, 0.0, 20.0, 10.0))
    );
    assert!(
        images(&doc)
            .iter()
            .all(|image| image.0.rgba == [255, 0, 0, 255])
    );
}

#[cfg(feature = "animated-gif")]
#[test]
fn a_backend_full_repaint_refreshes_the_animation_cache_and_deadline() {
    crate::host::register_scheme(AppSchemeHandler::new(Assets(gif(true))));
    let mut doc = document(0.0);
    doc.set_animation_time(50.0);
    // repaint_full uses the last sampled frame time, not the host clock.
    doc.inner.borrow_mut().tick_animations();
    doc.repaint_full();
    assert_eq!(images(&doc)[0].0.rgba, [0, 0, 255, 255]);
    assert_eq!(doc.next_timer_in(), Some(70.0));
    assert!(
        !doc.pump(&mut m()),
        "backend already painted the current frame"
    );
    doc.set_animation_time(120.0);
    let frame = doc.pump_timed(&mut m());
    assert!(frame.changed);
    assert_eq!(frame.damage, Some(Rect::new(0.0, 0.0, 32.0, 32.0)));
    assert_eq!(images(&doc)[0].0.rgba, [255, 0, 0, 255]);
}

#[cfg(feature = "animated-gif")]
#[test]
fn image_frames_update_view_lists_and_leave_the_page_alone() {
    crate::host::register_scheme(AppSchemeHandler::new(Assets(gif(true))));
    let mut doc = document(0.0);
    doc.set_window_views(true);
    let container = doc.query("#container").unwrap();
    doc.inner
        .borrow_mut()
        .open_view(container, "Animation".into(), false);
    doc.set_view_size(container, Size::new(100.0, 100.0));
    doc.pump(&mut m());
    let page = doc.display_list().clone();
    assert!(images(&doc).is_empty());
    doc.set_animation_time(50.0);
    let frame = doc.pump_timed(&mut m());
    assert!(frame.changed && frame.views);
    assert_eq!(frame.damage, Some(Rect::ZERO));
    assert_eq!(&page, doc.display_list());
    let mut count = 0;
    doc.view_display_list(container)
        .unwrap()
        .visit_images(|_, image, _| {
            assert_eq!(image.0.rgba, [0, 0, 255, 255]);
            count += 1;
        });
    assert_eq!(count, 2);
}

#[cfg(feature = "animated-gif")]
#[test]
fn view_transition_keeps_its_old_image_snapshot_frozen() {
    crate::host::register_scheme(AppSchemeHandler::new(Assets(gif(true))));
    let mut doc = document(0.0);
    let container = doc.query("#container").unwrap();
    assert!(doc.view_transition(
        Some(container),
        crate::view_transition::ViewTransitionOptions {
            duration: 100.0,
            ..Default::default()
        },
        |d| d.set_attribute(container, "style", "background-color:green")
    ));
    doc.set_animation_time(50.0);
    doc.pump(&mut m());
    let colors: Vec<_> = images(&doc)
        .iter()
        .map(|image| image.0.rgba.clone())
        .collect();
    assert_eq!(
        colors,
        [
            vec![255, 0, 0, 255],
            vec![255, 0, 0, 255],
            vec![0, 0, 255, 255],
            vec![0, 0, 255, 255]
        ]
    );
    doc.set_animation_time(120.0);
    doc.pump(&mut m());
    doc.set_animation_time(170.0);
    assert_eq!(
        doc.pump_timed(&mut m()).damage,
        Some(Rect::new(0.0, 0.0, 32.0, 32.0))
    );
}

#[cfg(not(feature = "animated-gif"))]
#[test]
fn without_feature_gif_keeps_static_frame_and_never_sets_a_timer() {
    crate::host::register_scheme(AppSchemeHandler::new(Assets(gif(true))));
    let mut doc = document(0.0);
    let first = images(&doc)[0].clone();
    doc.set_animation_time(50.0);
    assert!(!doc.pump(&mut m()));
    assert!(Arc::ptr_eq(&first.0, &images(&doc)[0].0));
    assert_eq!(doc.next_timer_in(), None);
    assert!(!doc.animating());
}
