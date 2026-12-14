use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Diagnostics(Mutex<Vec<String>>);
impl rwg::DiagnosticSink for Diagnostics {
    fn emit(&self, diagnostic: &rwg::Diagnostic) {
        if diagnostic.level >= rwg::DiagnosticLevel::Warn {
            self.0.lock().unwrap().push(format!("{diagnostic:?}"));
        }
    }
}

#[test]
fn css_caption_fixture_changes_schemes_without_replacing_focus_or_state() {
    let diagnostics = Arc::new(Diagnostics::default());
    rwg::set_diagnostics(diagnostics.clone());
    for mode in ["system", "system-light", "system-dark"] {
        for os_dark in [false, true] {
            let mut doc = rwg::Document::new();
            let fixed = match mode {
                "system-light" => Some(false),
                "system-dark" => Some(true),
                _ => None,
            };
            doc.set_dark_mode(fixed.unwrap_or(os_dark));
            doc.set_viewport(rwg::Size::new(800.0, 500.0));
            let page = include_str!("../src/theme.html")
                .replace("type=\"system\"", &format!("type=\"{mode}\""));
            doc.load_html(&page);
            for _ in 0..3 {
                doc.pump(&mut rwg::CrudeText);
            }
            let edit = doc.query("#state").unwrap();
            doc.eval_script("document.querySelector('#state').value = 'edited state'")
                .unwrap();
            let title = doc.query("title").unwrap();
            assert_eq!(
                doc.box_of(title).unwrap().h,
                48.0,
                "the system caption must participate in layout"
            );
            let label = doc.query("[role=label]").unwrap();
            assert!(
                doc.box_of(label).unwrap().w > 100.0,
                "caption foreground must have real geometry"
            );
            assert_eq!(doc.focused(), Some(edit));
            let initial = doc.box_of(edit).unwrap();
            for name in ["dark", "light", "auto", "dark", "light"] {
                doc.eval_script(&format!("setTheme('{name}')")).unwrap();
                for _ in 0..2 {
                    doc.pump(&mut rwg::CrudeText);
                }
                let expected = match name {
                    "dark" => true,
                    "light" => false,
                    _ => fixed.unwrap_or(os_dark),
                };
                assert_eq!(doc.dark_scheme(), expected);
                assert_eq!(doc.focused(), Some(edit));
                assert_eq!(doc.box_of(edit).unwrap(), initial);
                assert_eq!(
                    doc.eval_script("document.querySelector('#state').value")
                        .unwrap(),
                    "\"edited state\""
                );
            }
        }
    }
    let recorded = diagnostics.0.lock().unwrap();
    assert!(recorded.is_empty(), "{recorded:?}");
}
