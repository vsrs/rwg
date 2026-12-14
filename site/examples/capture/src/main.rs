//! The documentation's pictures, drawn by rwg's own renderer without a
//! window (`rwg::win::snapshot`, ADR-0198).
//!
//! Every `site/samples/<group>/<name>.html` is a small page whose markup the
//! site shows next to its picture. It starts with a comment that says how to
//! take the picture:
//!
//! ```html
//! <!-- shot
//! width: 420          the page's width in DIPs (default 480)
//! target: #shot       what to crop to (default `#shot`, else `body`)
//! pad: 8              DIPs around it (default 6)
//! focus: #name        keyboard focus, ring shown
//! hover: #ok          the pointer over it
//! -->
//! ```
//!
//! Images come from `samples/assets/`, served as `app:///name.png`
//! (`<img src="app:///meadow.png">`): the address an rwg app's own bundle
//! uses (ADR-0041).
//!
//! `samples/_shot.css` is prepended to every sample: the page's margins,
//! font and light / dark colours. Each sample is drawn twice, light and
//! dark (`prefers-color-scheme`), at 2x, into
//! `public/shots/<group>/<name>.{light,dark}.png`. `public/shots/manifest.json`
//! records a hash of each sample with the shared CSS, so `--check` can tell
//! a picture that no longer matches its sample.
//!
//! ```sh
//! cargo run -p rwg-docs-capture -- --all     # draw every sample
//! cargo run -p rwg-docs-capture -- --check   # are the pictures current?
//! cargo run -p rwg-docs-capture -- --toggle-switch
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The scale the pictures are drawn at; the site shows them at half size.
const SCALE: f32 = 2.0;

fn site() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// How to take one sample's picture.
struct Shot {
    width: f32,
    target: Option<String>,
    pad: f32,
    focus: Option<String>,
    hover: Option<String>,
}

fn directives(src: &str) -> Shot {
    let mut shot = Shot {
        width: 480.0,
        target: None,
        pad: 6.0,
        focus: None,
        hover: None,
    };
    let Some(body) = src
        .trim_start()
        .strip_prefix("<!-- shot")
        .and_then(|s| s.split_once("-->"))
        .map(|(b, _)| b)
    else {
        return shot;
    };
    for line in body.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.split("  ").next().unwrap_or("").trim().to_owned();
        match key.trim() {
            "width" => shot.width = value.parse().unwrap_or(shot.width),
            "pad" => shot.pad = value.parse().unwrap_or(shot.pad),
            "target" => shot.target = Some(value),
            "focus" => shot.focus = Some(value),
            "hover" => shot.hover = Some(value),
            _ => {}
        }
    }
    shot
}

/// Every sample under `samples/`, as `group/name` -> its path.
fn samples() -> BTreeMap<String, PathBuf> {
    let root = site().join("samples");
    let mut out = BTreeMap::new();
    let Ok(groups) = std::fs::read_dir(&root) else {
        return out;
    };
    for group in groups.flatten().filter(|e| e.path().is_dir()) {
        for f in std::fs::read_dir(group.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let p = f.path();
            if p.extension().is_some_and(|e| e == "html") {
                let name = format!(
                    "{}/{}",
                    group.file_name().to_string_lossy(),
                    p.file_stem().unwrap().to_string_lossy()
                );
                out.insert(name, p);
            }
        }
    }
    out
}

fn shared_css() -> String {
    std::fs::read_to_string(site().join("samples/_shot.css"))
        .unwrap_or_default()
}

/// FNV-1a over the sample, the shared CSS and the assets the sample
/// names: what its pictures were drawn from.
fn hash(sample: &str, css: &str) -> String {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let assets: Vec<u8> = assets_of(sample)
        .iter()
        .flat_map(|a| std::fs::read(assets_dir().join(a)).unwrap_or_default())
        .collect();
    for b in css
        .bytes()
        .chain([0])
        .chain(sample.bytes())
        .chain(assets)
    {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn assets_dir() -> PathBuf {
    site().join("samples/assets")
}

/// The `app:///` assets `sample` names, in order.
fn assets_of(sample: &str) -> Vec<String> {
    sample
        .split("app:///")
        .skip(1)
        .filter_map(|rest| rest.split(['"', '\'', ')', ' ']).next())
        .map(str::to_owned)
        .collect()
}

/// `samples/assets/` as an `app:///` bundle.
#[cfg(windows)]
struct SampleAssets;

#[cfg(windows)]
impl rwg::resources::AppAssets for SampleAssets {
    fn get(&self, path: &str) -> Option<rwg::resources::Response> {
        let path = path.trim_start_matches('/');
        if path.contains("..") {
            return None;
        }
        let bytes = std::fs::read(assets_dir().join(path)).ok()?;
        let kind = match path.rsplit('.').next()? {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            _ => return None,
        };
        Some(rwg::resources::Response::new(bytes, Some(kind.to_owned())))
    }
}

fn manifest_path() -> PathBuf {
    site().join("public/shots/manifest.json")
}

fn read_manifest() -> BTreeMap<String, String> {
    let text = std::fs::read_to_string(manifest_path()).unwrap_or_default();
    // a flat `{ "name": "hash", ... }`, one entry per line
    text.lines()
        .filter_map(|l| {
            let l = l.trim().trim_end_matches(',');
            let (k, v) = l.split_once(':')?;
            Some((
                k.trim().trim_matches('"').to_owned(),
                v.trim().trim_matches('"').to_owned(),
            ))
        })
        .collect()
}

fn write_manifest(m: &BTreeMap<String, String>) -> std::io::Result<()> {
    let body: Vec<String> = m
        .iter()
        .map(|(k, v)| format!("  \"{k}\": \"{v}\""))
        .collect();
    std::fs::write(manifest_path(), format!("{{\n{}\n}}\n", body.join(",\n")))
}

#[cfg(windows)]
fn draw(
    name: &str,
    src: &str,
    css: &str,
    dark: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let shot = directives(src);
    let height = 1200.0;
    let mut doc = rwg::Document::new();
    doc.set_viewport(rwg::Size::new(shot.width, height));
    doc.set_reduced_motion(true);
    doc.set_dark_mode(dark);
    doc.load_html(&format!("<style>{css}</style>{src}"));
    let mut text = rwg_text::default_engine();
    for _ in 0..4 {
        doc.pump(text.as_mut());
    }
    // its images load on the host's workers: pump until they've come in
    // and the page has settled
    if !assets_of(src).is_empty() {
        for i in 0..200 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            doc.pump(text.as_mut());
            if i >= 20 && !doc.needs_pump() {
                break;
            }
        }
    }
    let find = |doc: &rwg::Document, sel: &str| {
        doc.query(sel)
            .ok_or_else(|| format!("{name}: no element matches {sel:?}"))
    };
    if let Some(sel) = &shot.focus {
        let n = find(&doc, sel)?;
        doc.set_focus(Some(n), true);
    }
    if let Some(sel) = &shot.hover {
        let n = find(&doc, sel)?;
        let b = doc
            .box_of(n)
            .ok_or_else(|| format!("{name}: {sel} has no box"))?;
        let centre = rwg::Point::new(b.x + b.w / 2.0, b.y + b.h / 2.0);
        doc.pointer_moved(centre, rwg::events::Modifiers::default(), 0);
    }
    for _ in 0..4 {
        doc.pump(text.as_mut());
    }
    let target = match &shot.target {
        Some(sel) => find(&doc, sel)?,
        None => doc
            .query("#shot")
            .or_else(|| doc.query("body"))
            .ok_or("no body")?,
    };
    let b = doc
        .box_of(target)
        .ok_or_else(|| format!("{name}: the target has no box"))?;
    let p = shot.pad;
    let crop = rwg::Rect::new(b.x - p, b.y - p, b.w + 2.0 * p, b.h + 2.0 * p);
    let full =
        rwg::win::snapshot(&doc, rwg::Size::new(shot.width, height), SCALE)?;
    let pic = full.crop(crop, SCALE);
    let out = site().join("public/shots").join(format!(
        "{name}.{}.png",
        if dark { "dark" } else { "light" }
    ));
    std::fs::create_dir_all(out.parent().unwrap())?;
    image::save_buffer(
        &out,
        &pic.rgba,
        pic.width,
        pic.height,
        image::ColorType::Rgba8,
    )?;
    Ok(())
}

#[cfg(windows)]
fn draw_all() -> Result<(), Box<dyn std::error::Error>> {
    rwg::register_scheme(rwg::resources::AppSchemeHandler::new(SampleAssets));
    let css = shared_css();
    let mut manifest = BTreeMap::new();
    for (name, path) in samples() {
        let src = std::fs::read_to_string(&path)?.replace("\r\n", "\n");
        draw(&name, &src, &css, false)?;
        draw(&name, &src, &css, true)?;
        manifest.insert(name.clone(), hash(&src, &css));
        println!("drew {name}");
    }
    write_manifest(&manifest)?;
    Ok(())
}

/// Whether every sample has current pictures and every picture a sample.
fn check() -> bool {
    let css = shared_css();
    let manifest = read_manifest();
    let mut ok = true;
    let samples = samples();
    for (name, path) in &samples {
        let src = std::fs::read_to_string(path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        let fresh = manifest.get(name).is_some_and(|h| *h == hash(&src, &css));
        let drawn = ["light", "dark"].iter().all(|t| {
            site().join(format!("public/shots/{name}.{t}.png")).exists()
        });
        if !fresh || !drawn {
            println!(
                "stale: {name} (run `cargo run -p rwg-docs-capture -- --all`)"
            );
            ok = false;
        }
    }
    for name in manifest.keys().filter(|n| !samples.contains_key(*n)) {
        println!("orphan picture: {name} (its sample is gone)");
        ok = false;
    }
    ok
}

#[cfg(windows)]
fn toggle_switch() -> Result<(), Box<dyn std::error::Error>> {
    let (width, height) = (1000.0, 600.0);
    let mut doc = rwg::Document::new();
    doc.set_viewport(rwg::Size::new(width, height));
    doc.set_reduced_motion(true);
    doc.load_html(rwg_docs_toggle::PAGE);
    rwg_docs_toggle::install(&mut doc);
    doc.eval_script("onSwitchHostReady()")?;
    let mut text = rwg_text::default_engine();
    for _ in 0..6 {
        doc.pump(text.as_mut());
    }
    let pic = rwg::win::snapshot(&doc, rwg::Size::new(width, height), 1.0)?;
    let out = site().join("public/images/toggle-switch.png");
    image::save_buffer(
        &out,
        &pic.rgba,
        pic.width,
        pic.height,
        image::ColorType::Rgba8,
    )?;
    println!("Saved native rendering: {}", out.display());
    Ok(())
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--check") => std::process::exit(if check() { 0 } else { 1 }),
        Some("--toggle-switch") => toggle_switch(),
        Some("--all") | None => draw_all(),
        Some(other) => Err(format!("unknown argument {other:?}").into()),
    }
}

#[cfg(not(windows))]
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--check") {
        std::process::exit(if check() { 0 } else { 1 });
    }
    eprintln!("Drawing the pictures needs Windows (Direct2D / DirectWrite).");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_samples_assets_are_its_app_addresses() {
        assert_eq!(
            assets_of(
                "<img src=\"app:///a.png\"> <div style=\"background: url(app:///b.jpg)\">                 <img src='app:///c.gif'>"
            ),
            ["a.png", "b.jpg", "c.gif"]
        );
        assert!(assets_of("<p>no images</p>").is_empty());
    }

    #[test]
    fn directives_are_read_from_the_leading_comment() {
        let s = directives(
            "<!-- shot\nwidth: 300\nfocus: #a   the field\npad: 4\n-->\n<p>x</p>",
        );
        assert_eq!(s.width, 300.0);
        assert_eq!(s.focus.as_deref(), Some("#a"));
        assert_eq!(s.pad, 4.0);
        assert!(s.hover.is_none());
    }

    #[test]
    fn the_pictures_match_their_samples() {
        assert!(
            check(),
            "pictures are stale: cargo run -p rwg-docs-capture -- --all"
        );
    }
}
