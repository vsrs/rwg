//! Owned file selection, without reading or writing the selected files.
use rwg::dialogs::{FileDialogOptions, FileDialogResult, FileFilter, FolderDialogOptions};
use rwg::resources::{AppAssets, AppSchemeHandler, Response};

struct Assets;
impl AppAssets for Assets {
    fn get(&self, path: &str) -> Option<Response> {
        let (text, mime) = match path {
            "dialogs.js" => (include_str!("dialogs.js"), "text/javascript"),
            "dialogs.css" => (include_str!("dialogs.css"), "text/css"),
            _ => return None,
        };
        Some(Response::new(text.as_bytes().to_vec(), Some(mime.into())))
    }
}

fn report(window: rwg::Window, result: FileDialogResult, automatic: bool) {
    eprintln!("DIALOG rust result {result:?}");
    if automatic {
        window.close();
    } else {
        window.post(move |doc| {
            let _ = doc.call("showResult", &[rwg::Value::string(format!("{result:?}"))]);
        });
    }
}

/// An empty scenario opens the interactive sample. Named scenarios support
/// own-process native automation; they close after a result without file I/O.
pub fn open(scenario: &str) -> rwg::Window {
    rwg::register_scheme(AppSchemeHandler::new(Assets));
    let scenario = scenario.to_owned();
    let automatic = !scenario.is_empty();
    rwg::Window::builder()
        .base_url(rwg::Url::parse("app:///index.html").unwrap())
        .html(include_str!("dialogs.html"))
        .size(760.0, 620.0)
        .expose("host.scenario", move |_, _| {
            Ok(rwg::Value::string(&scenario))
        })
        .expose("host.result", move |call, args| {
            eprintln!(
                "DIALOG js result {}",
                args.first().unwrap_or(&rwg::Value::Null)
            );
            if automatic && let Some(window) = call.window() {
                window.close();
            }
            Ok(rwg::Value::Null)
        })
        .expose("host.select", move |call, args| {
            let window = call.window().ok_or("no owner")?;
            let mode = args.first().and_then(rwg::Value::as_str).unwrap_or("open");
            let save = mode.contains("save");
            let asynchronous = mode.contains("async");
            if mode.contains("folder") {
                let options = FolderDialogOptions {
                    caption: Some("rwg Rust folder dialog".into()),
                    multiple: mode.contains("multiple"),
                    ..Default::default()
                };
                if asynchronous {
                    window.open_folder_async(options, move |r| report(window, r, automatic));
                } else {
                    report(window, window.open_folder(options), automatic);
                }
                return Ok(rwg::Value::Null);
            }
            let options = FileDialogOptions {
                caption: Some("rwg Rust file dialog".into()),
                filters: vec![
                    FileFilter::new("Text", ["*.txt", "*.md"]),
                    FileFilter::new("All files", ["*.*"]),
                ],
                extension: Some("txt".into()),
                name: save.then(|| "untitled.txt".into()),
                multiple: mode.contains("multiple"),
                ..Default::default()
            };
            if save && asynchronous {
                window.save_file_async(options, move |r| {
                    report(window, r.map(|p| p.map(|p| vec![p])), automatic)
                });
            } else if asynchronous {
                window.open_file_async(options, move |r| report(window, r, automatic));
            } else {
                let result = if save {
                    window.save_file(options).map(|p| p.map(|p| vec![p]))
                } else {
                    window.open_file(options)
                };
                report(window, result, automatic);
            }
            Ok(rwg::Value::Null)
        })
        .open()
}
