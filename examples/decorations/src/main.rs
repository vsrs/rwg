//! Visual check for ADR-0047/-0048/-0049 (`text-decoration` painted as real
//! lines, not a `DrawTextLayout` fallback): underlined / struck-through /
//! overlined text should still take the colour-glyph path (emoji stay in
//! colour), and `text-decoration-style/-color/-thickness` /
//! `text-underline-offset` should all take visible effect, including real
//! dashed/dotted/wavy strokes (an `ID2D1StrokeStyle` / bezier path, not a
//! rect approximation) -- plus the rwg extensions (not CSS)
//! `text-underline-relative-offset` and `text-decoration-wavy-amplitude`/
//! `-wavelength`.
//!
//!   cargo run -p rwg-example-decorations

const PAGE: &str = include_str!("page.html");

fn main() {
    if let Err(e) = rwg::run_window("rwg - text-decoration", PAGE) {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
