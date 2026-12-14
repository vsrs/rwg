//! File selection contracts on a controllable, UI-thread backend.
use super::*;
use crate::system_dialogs::{
    FileDialogCompletion, FileDialogKind, FileDialogOptions, FileDialogResult, FileFilter,
    FolderDialogOptions, SystemDialogError,
};
use std::path::PathBuf;

pub(super) struct Backend {
    pub calls: RefCell<Vec<(FileDialogKind, FileDialogOptions)>>,
    pub result: RefCell<FileDialogResult>,
    pub pending: RefCell<Vec<FileDialogCompletion>>,
    pub cancelled: Cell<usize>,
    pub immediate: Cell<bool>,
}
impl Default for Backend {
    fn default() -> Self {
        Self {
            calls: RefCell::default(),
            result: RefCell::new(Ok(None)),
            pending: RefCell::default(),
            cancelled: Cell::new(0),
            immediate: Cell::new(false),
        }
    }
}
fn path(name: &str) -> PathBuf {
    std::env::temp_dir().join(name)
}
fn finish(p: &TestPlatform, result: FileDialogResult) {
    let done = p.dialogs.pending.borrow_mut().remove(0);
    done(result);
}

#[test]
fn immediate_backend_is_deferred_and_pending_owner_starts_after_platform_install() {
    let w = Window::builder().open();
    let result = Rc::new(RefCell::new(None));
    let r = result.clone();
    w.open_file_async(Default::default(), move |v| *r.borrow_mut() = Some(v));
    assert!(result.borrow().is_none());
    let p = Rc::new(TestPlatform::default());
    p.dialogs.immediate.set(true);
    *p.dialogs.result.borrow_mut() = Err(SystemDialogError::Unsupported);
    window::set_platform(p);
    assert!(result.borrow().is_none());
    window::run_pending();
    assert_eq!(*result.borrow(), Some(Err(SystemDialogError::Unsupported)));
    w.close();
}

#[test]
fn forced_quit_aborts_all_owners_once() {
    let p = install();
    let a = Window::builder().open();
    let b = Window::builder().open();
    let results = Rc::new(RefCell::new(Vec::new()));
    for w in [a, b] {
        let r = results.clone();
        w.open_file_async(Default::default(), move |v| r.borrow_mut().push(v));
    }
    window::quit();
    window::run_pending();
    assert_eq!(
        &*results.borrow(),
        &[
            Err(SystemDialogError::Aborted),
            Err(SystemDialogError::Aborted)
        ]
    );
    assert_eq!(p.dialogs.cancelled.get(), 2);
    finish(&p, Ok(None));
    finish(&p, Ok(None));
    window::run_pending();
    assert_eq!(results.borrow().len(), 2);
}

#[test]
fn synchronous_selection_cancel_errors_and_validation() {
    let p = install();
    let w = Window::builder().open();
    assert_eq!(w.open_file(Default::default()), Ok(None));
    *p.dialogs.result.borrow_mut() = Ok(Some(vec![path("picked.txt")]));
    assert_eq!(
        w.save_file(Default::default()),
        Ok(Some(path("picked.txt")))
    );
    *p.dialogs.result.borrow_mut() = Err(SystemDialogError::Native {
        code: 5,
        message: "denied".into(),
    });
    assert!(matches!(
        w.open_file(Default::default()),
        Err(SystemDialogError::Native { code: 5, .. })
    ));
    let before = p.dialogs.calls.borrow().len();
    let invalid = FileDialogOptions {
        multiple: true,
        ..Default::default()
    };
    assert!(matches!(
        w.save_file(invalid),
        Err(SystemDialogError::InvalidOptions(_))
    ));
    assert_eq!(p.dialogs.calls.borrow().len(), before);
    for options in [
        FileDialogOptions {
            caption: Some("bad\0title".into()),
            ..Default::default()
        },
        FileDialogOptions {
            path: Some("relative.txt".into()),
            ..Default::default()
        },
        FileDialogOptions {
            name: Some("../bad".into()),
            ..Default::default()
        },
        FileDialogOptions {
            extension: Some(".txt".into()),
            ..Default::default()
        },
        FileDialogOptions {
            filters: vec![FileFilter::new("Text", [""])],
            ..Default::default()
        },
    ] {
        assert!(options.validate(FileDialogKind::Open).is_err());
    }
    w.close();
    assert_eq!(
        w.open_file(Default::default()),
        Err(SystemDialogError::Closed)
    );
}

#[test]
fn async_is_deferred_busy_and_reentrant_completion_can_start_another_request() {
    let p = install();
    let w = Window::builder().open();
    let results = Rc::new(RefCell::new(Vec::new()));
    let r = results.clone();
    w.open_file_async(Default::default(), move |value| {
        r.borrow_mut().push(value);
        w.save_file_async(Default::default(), |_| {});
    });
    assert!(results.borrow().is_empty());
    assert_eq!(
        w.open_file(Default::default()),
        Err(SystemDialogError::Busy)
    );
    let busy = Rc::new(RefCell::new(None));
    let b = busy.clone();
    w.open_file_async(Default::default(), move |r| *b.borrow_mut() = Some(r));
    assert!(busy.borrow().is_none());
    window::run_pending();
    assert_eq!(*busy.borrow(), Some(Err(SystemDialogError::Busy)));
    finish(&p, Ok(None));
    assert!(results.borrow().is_empty());
    window::run_pending();
    assert_eq!(&*results.borrow(), &[Ok(None)]);
    assert_eq!(
        p.dialogs.calls.borrow().last().unwrap().0,
        FileDialogKind::Save
    );
    w.close();
    window::run_pending();
}

#[test]
fn closing_and_replacing_cancel_once_and_late_backend_completion_is_ignored() {
    let p = install();
    let w = Window::builder().html("<p>old</p>").open();
    let results = Rc::new(RefCell::new(Vec::new()));
    let r = results.clone();
    w.open_file_async(Default::default(), move |v| r.borrow_mut().push(v));
    w.with_document(|d| d.load_html("<p>new</p>")).unwrap();
    window::run_pending();
    assert_eq!(&*results.borrow(), &[Err(SystemDialogError::Aborted)]);
    finish(&p, Ok(Some(vec![path("stale.txt")])));
    window::run_pending();
    assert_eq!(results.borrow().len(), 1);
    let r = results.clone();
    w.open_file_async(Default::default(), move |v| r.borrow_mut().push(v));
    w.close();
    window::run_pending();
    assert_eq!(p.dialogs.cancelled.get(), 2);
    assert_eq!(results.borrow().len(), 2);
    finish(&p, Ok(None));
    window::run_pending();
    assert_eq!(results.borrow().len(), 2);
}

#[test]
fn backend_results_are_checked_and_multiple_keeps_one_item_as_a_vector() {
    let p = install();
    let w = Window::builder().open();
    for paths in [
        vec![],
        vec![PathBuf::from("relative")],
        vec![path("a"), path("b")],
    ] {
        *p.dialogs.result.borrow_mut() = Ok(Some(paths));
        assert!(matches!(
            w.open_file(Default::default()),
            Err(SystemDialogError::Native { .. })
        ));
    }
    *p.dialogs.result.borrow_mut() = Ok(Some(vec![path("a"), path("b")]));
    assert_eq!(
        w.open_file(FileDialogOptions {
            multiple: true,
            ..Default::default()
        })
        .unwrap()
        .unwrap()
        .len(),
        2
    );
    w.close();
}

#[test]
fn pending_owner_and_invalid_async_requests_do_not_complete_inline() {
    let w = Window::builder().open();
    assert_eq!(
        w.open_file(Default::default()),
        Err(SystemDialogError::NotReady)
    );
    let result = Rc::new(RefCell::new(None));
    let r = result.clone();
    w.save_file_async(
        FileDialogOptions {
            multiple: true,
            ..Default::default()
        },
        move |v| *r.borrow_mut() = Some(v),
    );
    assert!(result.borrow().is_none());
    window::run_pending();
    assert!(matches!(
        &*result.borrow(),
        Some(Err(SystemDialogError::InvalidOptions(_)))
    ));
    w.close();
}

#[test]
#[cfg(all(feature = "script", not(any(unix, windows, target_os = "wasi"))))]
fn script_file_urls_are_unsupported_but_cancellation_and_errors_survive() {
    use crate::system_dialogs::to_script;
    use rwg_value::Value;

    let options = Value::Map(vec![("path".into(), Value::string("file:///tmp/test"))]);
    for kind in [
        FileDialogKind::Open,
        FileDialogKind::Save,
        FileDialogKind::Folder,
    ] {
        assert!(matches!(
            FileDialogOptions::from_script(&options, kind),
            Err(SystemDialogError::Unsupported)
        ));
        let paths = vec![PathBuf::from("/tmp/test")];
        assert_eq!(
            to_script(Ok(Some(paths)), false, kind),
            Err(SystemDialogError::Unsupported)
        );
        assert_eq!(to_script(Ok(None), true, kind), Ok(Value::Null));
        assert_eq!(
            to_script(Err(SystemDialogError::Aborted), false, kind),
            Err(SystemDialogError::Aborted)
        );
    }
}

#[test]
#[cfg(all(feature = "script", any(unix, windows, target_os = "wasi")))]
fn script_options_and_file_urls_preserve_unicode_spaces_and_multiple_shape() {
    use rwg_value::Value;
    let selected = path("space # \u{0442}\u{0435}\u{0441}\u{0442}.txt");
    let value = crate::system_dialogs::to_script(
        Ok(Some(vec![selected.clone()])),
        true,
        FileDialogKind::Open,
    )
    .unwrap();
    let Value::Array(urls) = value else {
        panic!("multiple must remain an array");
    };
    let url = urls[0].as_str().unwrap();
    assert!(url.contains("%20") && url.contains("%23"));
    let options = FileDialogOptions::from_script(
        &Value::Map(vec![
            ("path".into(), Value::string(url)),
            ("filter".into(), Value::string("Text|*.txt;*.md|All|*.*")),
        ]),
        FileDialogKind::Open,
    )
    .unwrap();
    assert_eq!(options.path, Some(selected));
    assert_eq!(options.filters[0].patterns, ["*.txt", "*.md"]);
    assert_eq!(
        crate::system_dialogs::to_script(Ok(None), true, FileDialogKind::Open).unwrap(),
        Value::Null
    );
}

#[test]
#[cfg(all(feature = "script", any(unix, windows, target_os = "wasi")))]
fn script_sync_async_and_replaced_page_callbacks() {
    let p = install();
    let log = Rc::new(RefCell::new(Vec::new()));
    let record = log.clone();
    let w = Window::builder()
        .expose("record", move |_, args| {
            record.borrow_mut().push(args[0].to_string());
            Ok(rwg_value::Value::Null)
        })
        .html("<p>dialogs</p>")
        .open();
    *p.dialogs.result.borrow_mut() = Ok(Some(vec![path("sync.txt")]));
    w.with_document(|d| {
        d.eval_script("record(window.openFile()); window.openFileAsync({multiple:true}).then(v=>record(JSON.stringify(v))); record('after');").unwrap();
    }).unwrap();
    assert_eq!(log.borrow().len(), 2);
    finish(&p, Ok(Some(vec![path("one.txt")])));
    window::run_pending();
    w.with_document(|d| d.pump(&mut m())).unwrap();
    assert!(log.borrow().last().unwrap().starts_with("[\"file:"));
    w.with_document(|d| {
        d.eval_script("window.openFileAsync().then(()=>record('stale'),()=>record('stale error'));")
            .unwrap()
    })
    .unwrap();
    w.with_document(|d| d.load_html("<p>replacement</p>"))
        .unwrap();
    finish(&p, Ok(None));
    window::run_pending();
    w.with_document(|d| d.pump(&mut m())).unwrap();
    assert!(!log.borrow().iter().any(|s| s.starts_with("stale")));
    w.close();
}

#[test]
fn folder_selection_preserves_kind_paths_and_common_validation() {
    let p = install();
    let w = Window::builder().open();
    let first = path("folder space # \u{0442}");
    let second = path("second-folder");
    *p.dialogs.result.borrow_mut() = Ok(Some(vec![first.clone(), second.clone()]));
    assert_eq!(
        w.open_folder(FolderDialogOptions {
            caption: Some("Folders".into()),
            path: Some(first.clone()),
            multiple: true,
        }),
        Ok(Some(vec![first.clone(), second]))
    );
    let (kind, options) = p.dialogs.calls.borrow().last().unwrap().clone();
    assert_eq!(kind, FileDialogKind::Folder);
    assert_eq!(options.path, Some(first));
    assert_eq!(options.caption.as_deref(), Some("Folders"));
    assert!(options.name.is_none() && options.extension.is_none() && options.filters.is_empty());
    assert!(matches!(
        w.open_folder(Default::default()),
        Err(SystemDialogError::Native { .. })
    ));
    *p.dialogs.result.borrow_mut() = Ok(None);
    assert_eq!(w.open_folder(Default::default()), Ok(None));
    let calls = p.dialogs.calls.borrow().len();
    assert!(matches!(
        w.open_folder(FolderDialogOptions {
            path: Some("relative".into()),
            ..Default::default()
        }),
        Err(SystemDialogError::InvalidOptions(_))
    ));
    assert_eq!(p.dialogs.calls.borrow().len(), calls);
    w.close();
}

#[test]
fn folder_and_file_requests_share_reservation_and_abort_once() {
    let p = install();
    let w = Window::builder().open();
    let results = Rc::new(RefCell::new(Vec::new()));
    let r = results.clone();
    w.open_folder_async(Default::default(), move |v| r.borrow_mut().push(v));
    assert!(results.borrow().is_empty());
    let busy = Rc::new(RefCell::new(None));
    let b = busy.clone();
    w.open_file_async(Default::default(), move |v| *b.borrow_mut() = Some(v));
    assert!(busy.borrow().is_none());
    window::run_pending();
    assert_eq!(*busy.borrow(), Some(Err(SystemDialogError::Busy)));
    assert_eq!(p.dialogs.calls.borrow()[0].0, FileDialogKind::Folder);
    w.close();
    window::run_pending();
    assert_eq!(&*results.borrow(), &[Err(SystemDialogError::Aborted)]);
    finish(&p, Ok(Some(vec![path("late-folder")])));
    window::run_pending();
    assert_eq!(results.borrow().len(), 1);
    assert_eq!(p.dialogs.cancelled.get(), 1);
}

#[test]
#[cfg(all(feature = "script", any(unix, windows, target_os = "wasi")))]
fn folder_urls_and_options_have_directory_semantics() {
    use rwg_value::Value;
    let selected = path("folder space # \u{0442}");
    let value = crate::system_dialogs::to_script(
        Ok(Some(vec![selected.clone()])),
        true,
        FileDialogKind::Folder,
    )
    .unwrap();
    let Value::Array(urls) = value else {
        panic!("multiple must remain an array")
    };
    let url = urls[0].as_str().unwrap();
    assert!(
        url.ends_with('/') && url.contains("%20") && url.contains("%23") && url.contains("%D1%82")
    );
    let options = FileDialogOptions::from_script(
        &Value::Map(vec![("path".into(), Value::string(url))]),
        FileDialogKind::Folder,
    )
    .unwrap();
    assert_eq!(options.path, Some(selected));
    for (key, value) in [
        ("name", "file.txt"),
        ("extension", "txt"),
        ("filter", "Text|*.txt"),
    ] {
        assert!(matches!(
            FileDialogOptions::from_script(
                &Value::Map(vec![(key.into(), Value::string(value))]),
                FileDialogKind::Folder
            ),
            Err(SystemDialogError::InvalidOptions(_))
        ));
    }
}

#[test]
#[cfg(all(feature = "script", any(unix, windows, target_os = "wasi")))]
fn script_folder_sync_async_and_replaced_page_callbacks() {
    let p = install();
    let log = Rc::new(RefCell::new(Vec::new()));
    let record = log.clone();
    let w = Window::builder()
        .expose("record", move |_, args| {
            record.borrow_mut().push(args[0].to_string());
            Ok(rwg_value::Value::Null)
        })
        .html("<p>folders</p>")
        .open();
    *p.dialogs.result.borrow_mut() = Ok(Some(vec![path("folder")]));
    w.with_document(|d| {
        d.eval_script("record(window.openFolder()); window.openFolderAsync({multiple:true}).then(v=>record(JSON.stringify(v))); record('after');").unwrap();
    }).unwrap();
    assert_eq!(log.borrow().len(), 2);
    assert!(log.borrow()[0].ends_with('/'));
    assert_eq!(p.dialogs.calls.borrow()[0].0, FileDialogKind::Folder);
    finish(&p, Ok(Some(vec![path("one-folder")])));
    window::run_pending();
    w.with_document(|d| d.pump(&mut m())).unwrap();
    assert!(log.borrow().last().unwrap().starts_with("[\"file:"));
    w.with_document(|d| {
        d.eval_script(
            "window.openFolderAsync().then(()=>record('stale'),()=>record('stale error'));",
        )
        .unwrap()
    })
    .unwrap();
    w.with_document(|d| d.load_html("<p>replacement</p>"))
        .unwrap();
    finish(&p, Ok(None));
    window::run_pending();
    w.with_document(|d| d.pump(&mut m())).unwrap();
    assert!(!log.borrow().iter().any(|s| s.starts_with("stale")));
    w.close();
}
