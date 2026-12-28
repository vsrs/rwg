#![cfg(all(target_os = "macos", feature = "data-object"))]
//! Exercise the public API in a separate process. Concurrent first use
//! of the AppKit pasteboard server can race the system clipboard test.
use objc2_app_kit::NSPasteboard;
use rwg_clipboard::DataObject;
use std::path::PathBuf;

#[test]
fn native_formats_coexist_with_multiple_file_urls() {
    let data = DataObject::empty().unwrap();
    assert_ne!(
        data.native().name(),
        NSPasteboard::generalPasteboard().name()
    );
    assert!(data.set_files(&["relative"]).is_err());
    assert!(data.set_bytes("", &[1]).is_err());
    assert!(data.set_text("bad\0text").is_err());
    data.set_bytes("org.rwg.test", &[0, 255]).unwrap();
    data.set_html("<b>test</b>").unwrap();
    let paths = [
        std::env::current_exe().unwrap(),
        std::env::current_dir().unwrap(),
        PathBuf::from("/tmp/a b#1"),
    ];
    data.set_files(&paths).unwrap();
    data.set_text("note").unwrap();
    assert!(data.has_files());
    assert_eq!(data.file_paths().unwrap(), paths);
    assert_eq!(
        data.files()
            .unwrap()
            .iter()
            .map(|f| f.path.clone())
            .collect::<Vec<_>>(),
        paths
    );
    let formats = data.formats().unwrap();
    for (ty, expected) in [
        ("org.rwg.test", &[0, 255][..]),
        ("public.html", b"<b>test</b>"),
        ("public.utf8-plain-text", b"note"),
    ] {
        let format = formats
            .iter()
            .find(|f| f.name().as_deref() == Some(ty))
            .unwrap();
        assert_eq!(
            data.native().dataForType(format.native()).unwrap().to_vec(),
            expected
        );
    }
}
