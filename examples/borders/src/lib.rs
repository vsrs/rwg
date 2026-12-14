//! Independent CSS border gallery; no decorative canvas contours.

pub const STYLES: [&str; 10] = [
    "none", "hidden", "solid", "dashed", "dotted", "double", "groove", "ridge", "inset", "outset",
];

pub const SIZE: rwg::Size = rwg::Size::new(1120.0, 1000.0);

pub fn page() -> String {
    let mut html = String::from(
        r#"<!doctype html><html><head><style>
        :root { width: 1120px; height: 1000px; color-scheme: light dark; --ui-accent: #0067c0; --paper: #fff; --ink: #202020; --tile: #e3edf2; }
        :root:dark, :root.force-dark { --ui-accent: #63b8ff; --paper: #202020; --ink: #eee; --tile: #344550; }
        :root.force-dark { color-scheme: dark; }
        * { box-sizing: border-box; }
        body { margin: 0; padding: 20px; background: var(--paper); color: var(--ink); font: 14px system-ui; }
        h1 { font-size: 20px; margin: 0 0 8px; }
        p { margin: 4px 0 12px; }
        .row { display: flex; gap: 12px; margin-bottom: 10px; align-items: center; }
        .name { width: 70px; flex-shrink: 0; }
        .sample { width: 150px; height: 46px; flex-shrink: 0; background: var(--tile); border-color: var(--ui-accent); }
        .label { width: 150px; flex-shrink: 0; }
        .original { box-sizing: content-box; width: 400px; height: 160px; border: 2px dashed #0067c0; border-radius: 10px; }
        .mixed { width: 280px; height: 100px; border-width: 2px 7px 4px 1.5px;
                 border-style: dashed dotted double ridge; border-color: #0067c0 #b02060 #208040 #805020;
                 border-radius: 24px 8px 18px 0; }
    </style></head><body><h1>CSS border styles</h1>
    <p>CSS only. Tile backgrounds remain visible through gaps. Run with --dark for the dark theme.</p>
    <div class="row"><span class="name">Style</span><span class="label">6px square</span>
    <span class="label">6px rounded</span><span class="label">0.5px rounded</span>
    <span class="label">1px rounded</span><span class="label">1.5px rounded</span><span class="label">2px rounded</span></div>"#,
    );
    for style in STYLES {
        html.push_str(&format!("<div class=row><span class=name>{style}</span>"));
        for (column, (width, radius)) in [
            (6.0, 0),
            (6.0, 14),
            (0.5, 10),
            (1.0, 10),
            (1.5, 10),
            (2.0, 10),
        ]
        .iter()
        .enumerate()
        {
            html.push_str(&format!("<div id='{style}-{column}' class=sample style='border:{width}px {style} var(--ui-accent);border-radius:{radius}px'></div>"));
        }
        html.push_str("</div>");
    }
    html.push_str(r#"<p>Original 400 x 160 content box, 2px dashed, radius 10px; mixed sides, widths, colours and radii:</p>
        <div class=row><div id=original class=original></div><div id=mixed class=mixed></div></div>
        <p>Continuous joins: two sides, three sides, left/top wrap; dotted square and rounded.</p>
        <div class=row>
        <div id=join-two class=sample style='height:72px;border:2px dashed var(--ui-accent);border-style:dashed dashed none none;border-radius:18px'></div>
        <div id=join-three class=sample style='height:72px;border:2px dashed var(--ui-accent);border-left-style:none;border-radius:18px'></div>
        <div id=join-wrap class=sample style='height:72px;border:2px dashed var(--ui-accent);border-style:dashed none none dashed;border-radius:18px'></div>
        <div id=join-dots-square class=sample style='height:72px;border:6px dotted var(--ui-accent)'></div>
        <div id=join-dots-rounded class=sample style='height:72px;border:3px dotted var(--ui-accent);border-radius:18px'></div>
        <div id=join-dots-two class=sample style='height:72px;border:6px dotted var(--ui-accent);border-style:dotted dotted none none;border-radius:18px'></div>
        </div></body></html>"#);
    html
}

/// Explicit gallery selection, independent of the host's system-theme update.
pub fn page_for_theme(dark: bool) -> String {
    if dark {
        page().replacen("<html>", "<html class=force-dark>", 1)
    } else {
        page()
    }
}
