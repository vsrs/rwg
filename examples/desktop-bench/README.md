# Desktop benchmark

Run from the workspace root, one configuration at a time. Each invocation
starts a fresh process. Collect standard output as JSON Lines.

```sh
cargo run --release -p rwg-desktop-bench
cargo run --release -p rwg-desktop-bench --features script
cargo run --release -p rwg-desktop-bench --features a11y
cargo run --release -p rwg-desktop-bench --features script,a11y
```

Append `-- --window` to explore the same UI or `-- --sample-window` for a
live memory sample followed by automatic close. The window uses the native
host and display clock. It samples after a successful draw with populated
controls and the Ready status. A screen reader may activate the host's
optional accessibility adapter. The headless run always requests the
initial tree and subsequent updates when compiled with `a11y`.

Both variants construct the same DOM. `script` selects QuickJS providers
and handlers. Build this package by itself to avoid workspace feature
unification. The tree has 100000 synthetic locations and the table has
1000000 records with ten columns. Providers generate requested ranges
locally, without external I/O. Search and properties are layout fixtures.
The activity and notes panels use real textareas.

## Reading the results

The default run measures the first document load once, after text engine
creation, then 30 samples per operation on that document. Each sample
includes input, source delivery and all pumps until settled, including
accessibility when enabled. The native text backend is used on Windows
and macOS. GPU execution and composition are outside this timing interval.
The phase columns are separate medians in nanoseconds. Totals include
work outside those phases. Percentiles use nearest ranks.

- Resize changes width by 8 px per step over ten widths, repeated three times.
- Splitter drags the left divider over ten positions with a held pointer.
- Tabs alternate the visible editor. Refresh replaces the data revision.
- Wheel samples move 72 logical pixels per event within each control.
  Watch the realized row count when comparing runs. The table can
  scroll within one loaded page without fetching another.
- The table's scroll container opts into `scrollbar-drag: deferred`.
  Thumb moves advance a manual clock by 8 ms per sample. The thumb
  travels halfway down the track. Release measures the resulting seek
  once. A moving thumb must leave the document offset unchanged.
- Picker open and close exercise the All teams select after the seek.
  Open includes intrinsic measurement and surface sizing. Its total
  includes the internal sizing pumps, which do not expose phase timings.
  Native window creation and presentation require a live run.
- Refresh must retain the first row node. The ten-column table must keep
  fewer than 128 rows in this viewport throughout the run.

Windows reports the process working set, private committed bytes and peak
working set in bytes at startup and after each operation group. The peak
covers the entire process lifetime. The working set includes shared pages.
These counters include allocator overhead and native allocations and do
not measure GPU memory. QuickJS reports its heap separately in headless
script runs. It is already part of process memory. Other platforms omit
the Windows fields.
