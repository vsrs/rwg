use rwg::table::{Filter, FindSpec, FindStatus, Query, Sort, TableHandle};
use rwg::{CrudeText, Diagnostic, DiagnosticLevel, DiagnosticSink, Document, Size};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Recorder(Mutex<Vec<Diagnostic>>);
impl DiagnosticSink for Recorder {
    fn emit(&self, d: &Diagnostic) {
        self.0.lock().unwrap().push(d.clone());
    }
}

fn ready() -> (Document, TableHandle, Arc<Recorder>) {
    let mut d = Document::new();
    let recorder = Arc::new(Recorder::default());
    d.diagnostics().set_sink(recorder.clone());
    d.set_viewport(Size::new(900.0, 720.0));
    d.load_html(rwg_example_table::PAGE);
    let h = rwg_example_table::setup(&mut d);
    until(&mut d, |d| !d.query_all("#records tbody tr").is_empty());
    (d, h, recorder)
}
fn until(d: &mut Document, mut done: impl FnMut(&Document) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        d.pump(&mut CrudeText);
        if done(d) {
            break;
        }
        assert!(Instant::now() < deadline, "table worker did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
}
#[track_caller]
fn clean(recorder: &Recorder) {
    let diagnostics = recorder.0.lock().unwrap();
    assert!(
        !diagnostics.iter().any(|d| d.level >= DiagnosticLevel::Warn),
        "{diagnostics:?}"
    );
}

#[test]
fn worker_populates_real_merged_rows_without_script_or_diagnostics() {
    let (d, _, recorder) = ready();
    assert!(d.query("#records td[rowspan='2']").is_some());
    assert!(d.query_all("#records tbody tr").len() <= 512);
    assert_eq!(d.query_all("#records thead th").len(), 2);
    clean(&recorder);
}

#[test]
fn arrow_keys_paint_the_selected_virtual_row_in_one_pump() {
    use rwg::events::{Code, MouseButton, NamedKey};

    let (mut d, h, recorder) = ready();
    let table = d.query("#records").unwrap();
    let first = d.query("#records tbody td[field=value]").unwrap();
    let point = d.viewport_rect_of(first).unwrap().center();
    d.pointer_down(point, MouseButton::Left, Default::default());
    d.pointer_up(point, MouseButton::Left, Default::default());
    d.pump(&mut CrudeText);
    assert_eq!(h.selection(&d).unwrap().rows, [rwg::table::RowId(1)]);

    // Cross a merged group in both directions. Check before key-up or
    // another frame can hide a selection that lagged behind its model.
    for (key, code, id) in [
        (NamedKey::ArrowDown, Code::ArrowDown, 2),
        (NamedKey::ArrowDown, Code::ArrowDown, 3),
        (NamedKey::ArrowUp, Code::ArrowUp, 2),
        (NamedKey::ArrowUp, Code::ArrowUp, 1),
    ] {
        d.key_down(key, code, Default::default(), false);
        let changed = d.pump(&mut CrudeText);
        assert_eq!(h.selection(&d).unwrap().rows, [rwg::table::RowId(id)]);
        let row = d.query(&format!("#records tr[row-key='{id}']")).unwrap();
        assert_eq!(d.query_all("#records tr[aria-selected=true]"), [row]);
        let dom = d.dom();
        let active = dom.get_attribute(row, "id").unwrap();
        assert_eq!(
            dom.get_attribute(table, "aria-activedescendant"),
            Some(active)
        );
        drop(dom);
        assert!(changed, "missing paint for row {id}");
        d.key_up(key, code, Default::default());
    }
    clean(&recorder);
}

#[test]
fn complete_source_sort_filter_and_search_include_unloaded_records() {
    let (mut d, h, recorder) = ready();
    h.set_query(
        &mut d,
        Query {
            sort: vec![Sort {
                column: "value".into(),
                descending: true,
            }],
            filters: vec![Filter {
                column: "value".into(),
                text: "Record 09999".into(),
            }],
            ..Default::default()
        },
    )
    .unwrap();
    until(&mut d, |d| d.query_all("#records tbody tr").len() == 10);
    let first = d.query("#records tbody tr").unwrap();
    assert_eq!(d.dom().get_attribute(first, "row-key"), Some("100000"));
    clean(&recorder);
    h.set_query(&mut d, Query::default()).unwrap();
    until(&mut d, |d| !d.query_all("#records tbody tr").is_empty());
    clean(&recorder);
    let operation = h
        .find(
            &mut d,
            FindSpec {
                column: "value".into(),
                text: "Record 075123".into(),
                from: None,
                backwards: false,
            },
        )
        .unwrap();
    until(&mut d, |_| {
        matches!(
            operation.status(),
            FindStatus::Found(_) | FindStatus::Failed
        )
    });
    assert!(matches!(operation.status(), FindStatus::Found(Some(_))));
    assert!(
        d.query("#records tr[row-key='75124'][aria-selected='true']")
            .is_some()
    );
    clean(&recorder);
}

#[test]
fn sorting_restores_the_visible_stable_id_and_pixel_offset() {
    let (mut d, h, recorder) = ready();
    let operation = h
        .find(
            &mut d,
            FindSpec {
                column: "value".into(),
                text: "Record 075123".into(),
                from: None,
                backwards: false,
            },
        )
        .unwrap();
    until(&mut d, |_| {
        matches!(
            operation.status(),
            FindStatus::Found(_) | FindStatus::Failed
        )
    });
    assert!(matches!(operation.status(), FindStatus::Found(Some(_))));
    fn anchor(d: &Document) -> Option<(String, f32)> {
        let top = d.viewport_rect_of(d.query("#records thead")?)?.bottom();
        d.query_all("#records tbody tr")
            .into_iter()
            .find_map(|row| {
                let rect = d.viewport_rect_of(row)?;
                (rect.y <= top && rect.bottom() > top).then(|| {
                    (
                        d.dom().get_attribute(row, "row-key").unwrap().to_string(),
                        top - rect.y,
                    )
                })
            })
    }
    let before = anchor(&d).expect("visible source record");
    h.set_query(
        &mut d,
        Query {
            sort: vec![Sort {
                column: "value".into(),
                descending: true,
            }],
            ..Default::default()
        },
    )
    .unwrap();
    until(&mut d, |d| {
        anchor(d).is_some_and(|a| a.0 == before.0 && (a.1 - before.1).abs() < 2.0)
    });
    clean(&recorder);
}

#[test]
fn real_editor_persists_to_the_worker_and_refreshes_the_source_revision() {
    let (mut d, h, recorder) = ready();
    let first = d.query("#records tbody tr").unwrap();
    let id = rwg::table::RowId(
        d.dom()
            .get_attribute(first, "row-key")
            .unwrap()
            .parse()
            .unwrap(),
    );
    let editor = h.begin_edit(&mut d, id, "value".into()).unwrap();
    d.pump(&mut CrudeText);
    d.set_value(editor, "Updated by the worker");
    h.commit_edit(&mut d, editor).unwrap();
    until(&mut d, |d| {
        d.query("#records tbody")
            .is_some_and(|body| d.dom().text_content(body).contains("Updated by the worker"))
    });
    assert!(d.dom().get(editor).is_none());
    clean(&recorder);
}

#[test]
#[ignore = "writes a real-render PNG for visual review"]
fn render_snapshot() {
    let (mut d, _, recorder) = ready();
    #[cfg(target_os = "linux")]
    let mut text = Box::<rwg::linux::Text>::default();
    #[cfg(not(target_os = "linux"))]
    let mut text = rwg_text::default_engine();
    d.set_viewport(Size::new(899.0, 720.0));
    d.pump(text.as_mut());
    d.set_viewport(Size::new(900.0, 720.0));
    for _ in 0..4 {
        d.pump(text.as_mut());
    }
    #[cfg(windows)]
    let shot = rwg::win::snapshot(&d, Size::new(900.0, 720.0), 1.0).unwrap();
    #[cfg(target_os = "macos")]
    let shot = rwg::mac::snapshot(&d, Size::new(900.0, 720.0), 1.0).unwrap();
    #[cfg(target_os = "linux")]
    let shot = rwg::linux::snapshot(&d, Size::new(900.0, 720.0), 1.0).unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/shots/native-table.png");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::save_buffer(
        path,
        &shot.rgba,
        shot.width,
        shot.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
    clean(&recorder);
}
