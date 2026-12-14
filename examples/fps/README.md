# Native and JS frame throughput

Run from the repository root on Windows or macOS.

~~~sh
cargo run --release -p rwg-example-fps --features vsync -- both uncapped 100 6
cargo run --release -p rwg-example-fps --features vsync -- both vsync 100 6
cargo run --release -p rwg-example-fps --features vsync -- both timer 100 6
~~~

Arguments in order, all optional:

- `both` (Rust then JS), `native` or `js`.
- `uncapped` (maximum draw throughput), `vsync` (display clock)
  or `timer` (16 ms timer).
- Particle count, 1 to 10000. Default 100.
- Seconds per measurement, 1 to 600. Default 6.

Both drivers cache their element handles once and update the same CSS
transforms before layout. Each warms up for one second. The window title
uses the latest 16 intervals, refreshed at most four times a second.
The console receives one JSON object per driver, then the window closes.

- `pacing` is the actual mode, including any fallback to Timer.
- `frames` counts complete draw-to-draw intervals over `seconds`.
- `avg_fps` is the whole-run rate.
- `max_fps_1s` is the best rolling rate over at least one second.
- `p95_ms` is the 95th percentile of draw intervals, including stalls.

Keep the window visible at its original size on the same display. Avoid
other CPU/GPU work. Repeat runs and compare medians. A successful draw
means Direct2D EndDraw or an image handed to the AppKit layer. The
compositor may discard intermediate draws. Uncapped FPS can exceed
the physical refresh rate. Waiting while minimized counts as elapsed time.

## Picking the clock in an application

Enable the `vsync` feature on the `rwg` dependency. Windows now follow
the display by default. Override the setting per window for profiling.

~~~rust
rwg::Window::builder()
    .frame_pacing(rwg::FramePacing::Uncapped)
    .html(PAGE)
    .open();
~~~

Uncapped removes the frame wait. An idle window still sleeps. Use a
CSS animation, JS `requestAnimationFrame` or `Document::animate` to
request updates. `Document::on_frame_rendered` observes draws without
requesting more work.

## Checks

~~~sh
cargo test -p rwg-example-fps --features vsync
~~~

On Windows, set `RWG_GUI_SMOKE_FILTER=fps` before running
`cargo run -p xtask -- gui-smoke` to exercise both clocks in real windows.
