# CSS border gallery

<img src="../../site/public/gallery/borders.png" width="800" alt="A grid comparing border styles, widths and corner shapes">

Run `cargo run -p rwg-example-borders`, optionally with `-- --dark`.
All borders come from CSS; there is no decorative canvas outline.

The gallery covers all ten parsed styles, square and rounded corners,
0.5/1/1.5/2/6px widths, mixed side styles/colours/widths/radii, and the
original 400x160 content box with a 2px dashed border and 10px radius.
Six additional samples cover continuous chains of two/three matching sides,
left/top wrapping, and dotted square/rounded joins (ADR-0299).

`cargo test -p rwg-example-borders` checks diagnostics, computed styles,
display lists and (on Windows) real Direct2D pixels at four DPI scales.

`cargo run -p rwg-example-borders -- --snapshot` writes light/dark Windows
snapshots at 100/125/150/200% into `target/shots/borders-*.png`.

`cargo run -p rwg-example-borders --release -- --measure` reports the median
cost of shared geometry plus recording for 400x160 borders. Solid reports
only the fast-path eligibility check, not native solid rendering.
