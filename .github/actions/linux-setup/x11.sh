#!/usr/bin/env bash
# Run under xvfb-run so clipboard, DPI and pointer grabs are isolated.
set -euo pipefail
export RWG_CI_DISPLAY=managed RWG_BACKEND=x11 LIBGL_ALWAYS_SOFTWARE=1
openbox --sm-disable &
wm=$!
trap 'kill "$wm" 2>/dev/null || true' EXIT
for i in {1..100}; do
    if xprop -root _NET_SUPPORTING_WM_CHECK | grep -q 'window id'; then break; fi
    sleep 0.1
done
xprop -root _NET_SUPPORTING_WM_CHECK | grep 'window id'
cargo run --locked -p xtask -- gui-smoke
export RWG_LIVE_X11=1 RWG_SCALE=1.5
cargo test --locked -p rwg-linux --no-default-features --features x11 --test live
# A missing Wayland compositor must fall back before opening any windows.
env -u WAYLAND_SOCKET WAYLAND_DISPLAY=/nonexistent/rwg RWG_BACKEND=wayland,x11 \
    cargo test --locked -p rwg-linux --test live
