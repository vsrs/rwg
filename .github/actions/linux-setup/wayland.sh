#!/usr/bin/env bash
set -euo pipefail
unset DISPLAY WAYLAND_SOCKET
XDG_RUNTIME_DIR=$(mktemp -d)
export XDG_RUNTIME_DIR WAYLAND_DISPLAY=rwg-test LIBGL_ALWAYS_SOFTWARE=1
weston --backend=headless-backend.so --shell=kiosk-shell.so --no-config \
    --socket="$WAYLAND_DISPLAY" --idle-time=0 &
server=$!
trap 'kill "$server" 2>/dev/null || true' EXIT
for i in {1..100}; do
    if test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"; then break; fi
    sleep 0.1
done
test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"
cargo test --locked -p rwg-linux --no-default-features --features wayland --lib \
    first_swap_attaches_the_configured_buffer -- --ignored
RWG_BACKEND=wayland cargo test --locked -p rwg-linux --no-default-features --features wayland --test wayland
RWG_BACKEND=auto RWG_LIVE_WAYLAND=1 cargo test --locked -p rwg-linux --test wayland
