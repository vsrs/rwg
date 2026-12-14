//! Real resources verify independent GIF/WebP features and shared deadlines.

use super::*;
use rwg_resources::{AppAssets, AppSchemeHandler, Response};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WEBP: &[u8] = include_bytes!("../../../rwg-image/tests/fixtures/two.webp");

struct Assets;
impl AppAssets for Assets {
    fn get(&self, path: &str) -> Option<Response> {
        let (bytes, mime) = if path.ends_with(".gif") {
            (super::gif_images::gif(true), "image/gif")
        } else {
            (WEBP.to_vec(), "image/webp")
        };
        Some(Response::new(bytes, Some(mime.into())))
    }
}

fn images(doc: &Document) -> Vec<rwg_gfx::ImageHandle> {
    doc.display_list()
        .iter()
        .filter_map(|cmd| match cmd {
            DrawCmd::Image { image, .. } | DrawCmd::BackgroundImage { image, .. } => {
                Some(image.clone())
            }
            _ => None,
        })
        .collect()
}

fn document(html: &str, count: usize) -> Document {
    crate::host::register_scheme(AppSchemeHandler::new(Assets));
    let mut doc = Document::new();
    doc.set_animation_time(0.0);
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(html);
    let deadline = Instant::now() + Duration::from_secs(5);
    while images(&doc).len() != count {
        doc.pump(&mut m());
        assert!(Instant::now() < deadline, "Images did not load");
        std::thread::sleep(Duration::from_millis(1));
    }
    doc
}

#[test]
fn webp_image_and_background_obey_the_separate_feature() {
    let mut doc = document(
        "<style>img,#background{width:16px;height:16px} #background{background-image:url(app:///two.webp)}</style><div id=container><img src='app:///two.webp'><div id=background></div></div>",
        2,
    );
    let first = images(&doc);
    assert!(Arc::ptr_eq(&first[0].0, &first[1].0));
    assert_eq!(
        doc.next_timer_in(),
        cfg!(feature = "animated-webp").then_some(80.0)
    );
    doc.set_animation_time(80.0);
    let stats = doc.pump_timed(&mut m());
    let second = images(&doc);
    assert_eq!(
        Arc::ptr_eq(&first[0].0, &second[0].0),
        !cfg!(feature = "animated-webp")
    );
    assert!(Arc::ptr_eq(&second[0].0, &second[1].0));
    assert_eq!(stats.restyle, Duration::ZERO);
    assert_eq!(stats.layout, Duration::ZERO);
    let container = doc.query("#container").unwrap();
    doc.set_attribute(container, "style", "display:none");
    doc.pump(&mut m());
    assert_eq!(doc.next_timer_in(), None);
}

#[test]
fn mixed_formats_keep_independent_features_and_choose_the_first_deadline() {
    let mut doc = document("<img src='app:///two.gif'><img src='app:///two.webp'>", 2);
    let initial = images(&doc);
    let deadline = if cfg!(feature = "animated-gif") {
        Some(50.0)
    } else {
        cfg!(feature = "animated-webp").then_some(80.0)
    };
    assert_eq!(doc.next_timer_in(), deadline);
    doc.set_animation_time(50.0);
    doc.pump(&mut m());
    let middle = images(&doc);
    assert_eq!(
        Arc::ptr_eq(&initial[0].0, &middle[0].0),
        !cfg!(feature = "animated-gif")
    );
    assert!(Arc::ptr_eq(&initial[1].0, &middle[1].0));
    doc.set_animation_time(80.0);
    doc.pump(&mut m());
    let next = images(&doc);
    assert_eq!(
        Arc::ptr_eq(&initial[1].0, &next[1].0),
        !cfg!(feature = "animated-webp")
    );
    assert_eq!(
        doc.next_timer_in(),
        if cfg!(feature = "animated-gif") {
            Some(40.0)
        } else {
            cfg!(feature = "animated-webp").then_some(120.0)
        }
    );
}
