//! The documentation's launcher: the quickstart page, the toggle-switch
//! comparison, or any sample the site shows a picture of
//! (`site/samples/<group>/<name>.html`, read from disk, with the pictures'
//! shared styles) in a real window.
//!
//! ```sh
//! cargo run -p rwg-docs-host                       # the quickstart page
//! cargo run -p rwg-docs-host -- controls/checkbox-states
//! cargo run -p rwg-docs-host -- --list
//! ```

include!("../../catalog.rs");

#[cfg(any(windows, target_os = "macos"))]
fn samples() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

#[cfg(any(windows, target_os = "macos"))]
fn list() {
    for page in CHECKPOINTS {
        println!("{}  {}", page.name, page.title);
    }
    println!("toggle-switch  Rust and JavaScript toggle switches");
    let mut names = Vec::new();
    for group in std::fs::read_dir(samples()).into_iter().flatten().flatten() {
        if !group.path().is_dir() {
            continue;
        }
        for f in std::fs::read_dir(group.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let p = f.path();
            if p.extension().is_some_and(|e| e == "html") {
                names.push(format!(
                    "{}/{}",
                    group.file_name().to_string_lossy(),
                    p.file_stem().unwrap().to_string_lossy()
                ));
            }
        }
    }
    names.sort();
    for n in names {
        println!("{n}  sample");
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn open(title: &str, size: rwg::Size, html: &str) {
    let title = title.to_owned();
    rwg::Window::builder()
        .size(size.w, size.h)
        .html(html)
        // the page's own <title> first
        .on_ready(move |_, document| {
            if document.title().is_none() {
                document.set_title(&title);
            }
        })
        .open();
    if let Err(error) = rwg::run() {
        eprintln!("Could not open the example: {error:?}");
        std::process::exit(1);
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn main() {
    let name = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "quickstart".into());
    if name == "--list" {
        list();
        return;
    }
    if name == "toggle-switch" {
        rwg::Window::builder()
            .title("rwg - toggle switches")
            .size(1000.0, 600.0)
            .html(rwg_docs_toggle::PAGE)
            .on_ready(|_, document| {
                rwg_docs_toggle::install(document);
                if let Err(error) = document.eval_script("onSwitchHostReady()")
                {
                    eprintln!("Switch initialization failed: {error:?}");
                }
            })
            .open();
        if let Err(error) = rwg::run() {
            eprintln!("Could not open toggle example: {error:?}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(page) = CHECKPOINTS.iter().find(|page| page.name == name) {
        open(page.title, rwg::Size::new(1000.0, 720.0), page.html);
        return;
    }
    let path = samples().join(format!("{name}.html"));
    let Ok(src) = std::fs::read_to_string(&path) else {
        eprintln!(
            "Unknown page {name:?}. Use --list to see the available names."
        );
        std::process::exit(2);
    };
    let css = std::fs::read_to_string(samples().join("_shot.css"))
        .unwrap_or_default();
    open(
        &format!("rwg - {name}"),
        rwg::Size::new(560.0, 420.0),
        &format!("<style>{css}</style>{src}"),
    );
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() {
    eprintln!(
        "The supplied native window host requires Windows or macOS. Run cargo test -p rwg-docs-verify for headless UI checks."
    );
    std::process::exit(1);
}
