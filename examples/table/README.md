# Native tables

<img src="../../site/public/gallery/table.png" width="800" alt="A table with merged headers above a searchable grid of 100,000 records">

Run `cargo run -p rwg-example-table`. This example enables table/grid and native
accessibility, with no script feature. An ordinary DOM table demonstrates
multirow headers and merged rows. A worker-backed table has 100000 records,
named normal/pair templates, a virtual tbody, native selection/keyboard,
CSS-constrained resize, find/filter/sort and versioned real input editors.

Run headless behavior/diagnostics checks with
`cargo test -p rwg-example-table`. The ignored `render_snapshot` test writes
`target/shots/native-table.png` using the native renderer and text engine.

See the [table implementation](../../crates/rwg-engine/src/table.rs). Opt-in performance measurements are available
with `cargo run -p rwg-bench --release --features table -- --table-only --json`.
Their `nodes` field is the logical row count; the benchmark asserts a bounded
materialized DOM and reports allocator churn and retained Rust heap.

For the optional JS provider, run
`cargo run -p rwg-example-table --features script -- --js`.
The default run remains the no-script Rust-source example. The JS page uses
the same named recipes, virtual body, native keyboard/selection, resize and
real editors, with Promise-delivered pages and versioned edit replies.
