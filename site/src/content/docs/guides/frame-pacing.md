---
title: "Frame pacing: VSync, Uncapped and Timer"
description: Choose when a window prepares its next animation frame and compare Rust and JavaScript draw rates with the FPS example.
---

For smooth [UI animation](/guides/animation/), start with **VSync**. To find out how much work your application can fit into a frame, try **Uncapped**. **Timer** lets you compare those modes with a fixed 16 ms interval.

## Choose a clock for a window

On Windows and macOS, without the [`vsync` feature](/getting-started/installation/#choosing-features), rwg uses a 16 ms timer for continuous animation. Enable the feature in `Cargo.toml` to make VSync the default on those hosts and expose `rwg::FramePacing` on all platforms.

The Linux host always enables the engine's display clock. On X11, VSync uses X Present when the server and `libXpresent` support it. If Present is unavailable or a notification takes longer than 150 ms, the window switches to the 16 ms timer.

```toml
[dependencies]
rwg = { version = "{{rwgVersion}}", features = ["vsync"] }
```

You can override that choice for one window. For example, to profile a page that already has an animation running, open it with `FramePacing::Uncapped`.

```rust
rwg::Window::builder()
    .frame_pacing(rwg::FramePacing::Uncapped)
    .html(PAGE)
    .open();
```

| Mode | When rwg prepares the next frame |
| --- | --- |
| `FramePacing::Vsync` | The graphics system signals that it is time to prepare a frame. At 60 Hz a refresh takes about 16.7 ms. At 120 Hz it takes about 8.3 ms. |
| `FramePacing::Uncapped` | As soon as the event loop and renderer can handle more work. This can use more CPU and GPU time than VSync. |
| `FramePacing::Timer` | When the 16 ms timer fires. The OS can deliver a timer late, and its ticks can fall between display refreshes. |

All three modes let an idle window sleep. Even in Uncapped mode, rwg stops requesting frames when the animation ends and the UI has no pending changes. Windows and macOS report a diagnostic when the display clock fails and the window switches to Timer.

## Read the FPS results

The `fps` example moves 100 particles along the same paths, first in Rust and then in JavaScript. Both update the same CSS transforms. On a 60 Hz Windows display, both kept up with VSync. Uncapped revealed how much faster each could draw.

| Mode | Rust average FPS | JS average FPS | Rust best 1 s FPS | JS best 1 s FPS |
| --- | ---: | ---: | ---: | ---: |
| VSync | 59.99 | 60.00 | 60.09 | 60.17 |
| Uncapped | 625.09 | 581.37 | 707.79 | 605.16 |
| Timer | 43.19 | 43.00 | 44.60 | 44.73 |

The table shows medians from three release runs per mode on December 18, 2026. Both drivers ran on the same machine. Each warmed up for one second and ran for four more. To repeat the test, run this command from the rwg repository root, then replace `uncapped` with `vsync` and `timer`.

```sh
cargo run --release -p rwg-example-fps --features vsync -- both uncapped 100 4
```

The window title shows the rate over the last 16 draw intervals. A reading of **337 FPS** means roughly 3 ms per successful draw. A 60 Hz display can still show only 60 refreshes per second. The compositor can skip intermediate draws.

The console reports the average over the full run (`avg_fps`) and the best rate sustained for at least one second (`max_fps_1s`). To spot uneven motion, check `p95_ms`. In each run, 95% of draw intervals were at or below this value. For Rust, the median p95 was 17.8 ms with VSync and 34.5 ms with Timer.
