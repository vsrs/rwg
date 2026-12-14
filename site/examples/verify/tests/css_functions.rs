#[path = "../src/css_lab.rs"]
mod css_lab;
#[path = "../src/css_lab_extended.rs"]
mod css_lab_extended;

use rwg::{Color, Document, Size};

fn color(css: &str) -> Color {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.register_css_function("lab", css_lab::Lab).unwrap();
    doc.load_html(&format!(
        "<style>body {{ color: black }} #sample {{ color: {css} }}</style><div id=sample>x</div>"
    ));
    doc.pump(&mut rwg::CrudeText);
    doc.computed_style(doc.query("#sample").unwrap())
        .unwrap()
        .color
}

#[test]
fn lab_reference_colors_and_percentage_channels() {
    assert_eq!(color("lab(0 0 0)"), Color::BLACK);
    assert_eq!(color("lab(100% 0 0)"), Color::WHITE);
    assert_eq!(color("lab(50 0 0)"), Color::rgb(119, 119, 119));
    // D50 Lab coordinates of sRGB red, rounded to four decimals.
    assert_eq!(color("lab(54.2905 80.8049 69.8910)"), Color::rgb(255, 0, 0));
    assert_eq!(color("lab(60% 20% -10%)"), color("lab(60 25 -12.5)"));
}

#[test]
fn lab_resolves_variables_and_survives_stylesheet_rebuilds() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html("<style>:root { --lightness: 50% } #sample { color: lab(var(--lightness) 0 0) }</style><div id=sample>x</div>");
    // Late registration must restyle the loaded document too.
    doc.register_css_function("lab", css_lab::Lab).unwrap();
    doc.pump(&mut rwg::CrudeText);
    let node = doc.query("#sample").unwrap();
    assert_eq!(
        doc.computed_style(node).unwrap().color,
        Color::rgb(119, 119, 119)
    );
    doc.add_author_css("#sample { background-color: lab(100% 0 0) }");
    doc.pump(&mut rwg::CrudeText);
    let style = doc.computed_style(node).unwrap();
    assert_eq!(style.color, Color::rgb(119, 119, 119));
    assert_eq!(style.background_color, Color::WHITE);
    assert!(doc.register_css_function("LAB", css_lab::Lab).is_err());
}

#[test]
fn lab_rejects_unsupported_syntax_and_units_without_panicking() {
    for css in [
        "lab(50, 0, 0)",
        "lab(50 0)",
        "lab(50px 0 0)",
        "lab(none 0 0)",
        "lab(50 0 0 / 0.5)",
    ] {
        // Invalid declarations leave the inherited/default black text color.
        assert_eq!(color(css), Color::BLACK, "{css}");
    }
}

fn extended_color(css: &str) -> Color {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.register_css_function("lab", css_lab_extended::ExtendedLab)
        .unwrap();
    doc.load_html(&format!(
        "<style>body {{ color: black }} #sample {{ color: {css} }}</style><div id=sample>x</div>"
    ));
    doc.pump(&mut rwg::CrudeText);
    doc.computed_style(doc.query("#sample").unwrap())
        .unwrap()
        .color
}

#[test]
fn extended_lab_alpha_missing_and_math() {
    assert_eq!(
        extended_color("lab(50 0 0/50%)"),
        Color::rgba(119, 119, 119, 128)
    );
    assert_eq!(
        extended_color("lab(50 none none / none)"),
        Color::rgba(119, 119, 119, 0)
    );
    assert_eq!(
        extended_color("lab(calc(20% + 30) 0 0 / calc(1 / 2))"),
        Color::rgba(119, 119, 119, 128)
    );
    assert_eq!(
        extended_color("lab(clamp(0, 50, 100) min(0, 10) max(-10, 0))"),
        Color::rgb(119, 119, 119)
    );
    assert_eq!(extended_color("lab(120 80 -50 / 2)"), Color::WHITE);
    assert_eq!(extended_color("lab(-20 80 -50)"), Color::BLACK);
    assert_eq!(
        extended_color("lab(60% 20% -10%)"),
        color("lab(60 25 -12.5)")
    );
    let parsed =
        css_lab_extended::parse_lab_arguments("50 none 0 / none").unwrap();
    assert_eq!(parsed.a, None);
    assert_eq!(parsed.b, Some(0.0));
    assert_eq!(parsed.alpha, None);
}

#[test]
fn extended_lab_invalid_arguments_and_css_variables() {
    for css in [
        "lab(50, 0, 0)",
        "lab(50 0)",
        "lab(50px 0 0)",
        "lab(50 0 0 /)",
        "lab(50 0 0 / 1 / 2)",
        "lab(calc(1 / 0) 0 0)",
        "lab((50) 0 0)",
    ] {
        assert_eq!(extended_color(css), Color::BLACK, "{css}");
    }
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.register_css_function("lab", css_lab_extended::ExtendedLab)
        .unwrap();
    doc.load_html("<style>:root { --tone: 50% 0 0; --alpha: 50%; } #sample { background-color: lab(var(--tone) / var(--alpha)); }</style><div id=sample>x</div>");
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(
        doc.computed_style(doc.query("#sample").unwrap())
            .unwrap()
            .background_color,
        Color::rgba(119, 119, 119, 128)
    );
}

#[test]
fn extended_lab_inside_color_mix() {
    // the nested call reaches the source parser too, slash and math included;
    // the mix is premultiplied, as color-mix() is
    assert_eq!(
        extended_color("color-mix(in srgb, lab(100% 0 0 / 50%), black)"),
        Color::rgba(255, 255, 255, 128).mix_premultiplied(Color::BLACK, 0.5)
    );
    assert_eq!(
        extended_color(
            "color-mix(in srgb, lab(calc(20% + 30) 0 0 / calc(1 / 2)) 50%, white)"
        ),
        Color::rgba(119, 119, 119, 128).mix_premultiplied(Color::WHITE, 0.5)
    );
    // an invalid nested Lab drops the whole declaration
    assert_eq!(
        extended_color("color-mix(in srgb, lab(50 0 0 / 1 / 2), white)"),
        Color::BLACK
    );
}
