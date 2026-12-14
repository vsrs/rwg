use super::*;

#[test]
fn builtin_semantics_and_native_properties_follow_feature_ownership() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<input id=i value=hello><textarea id=t>hello</textarea><meter id=g value=0.5></meter>",
    );
    doc.pump(&mut m());
    let input = doc.query("#i").unwrap();
    // Native property dispatch remains available without the JS runtime.
    assert!(
        doc.set_property(input, "selectionStart", &rwg_value::Value::Float(1.0))
            .unwrap()
            .is_ok()
    );
    let d = doc.inner.borrow();
    for selector in ["#i", "#t", "#g"] {
        let id = doc.query(selector).unwrap();
        let Some(list) = d.behaviors.get(&id) else {
            continue;
        };
        for attached in list {
            println!(
                "control_size {selector}={}",
                std::mem::size_of_val(&*attached.ctl)
            );
            let field = attached.ctl.field_text(id, &d.dom);
            if selector != "#g" {
                assert_eq!(field.is_some(), cfg!(feature = "a11y"));
            } else {
                assert_eq!(attached.ctl.describe(id).is_some(), cfg!(feature = "a11y"));
            }
        }
    }
}
