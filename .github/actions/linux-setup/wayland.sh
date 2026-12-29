#!/usr/bin/env bash
set -euo pipefail
unset DISPLAY WAYLAND_SOCKET
XDG_RUNTIME_DIR=$(mktemp -d)
export XDG_RUNTIME_DIR WAYLAND_DISPLAY=rwg-test LIBGL_ALWAYS_SOFTWARE=1

stop_weston() {
    trap - EXIT
    kill "$server" 2>/dev/null || true
    wait "$server" || true
}

start_weston() {
    weston --backend=headless-backend.so --shell="$1" \
        --socket="$WAYLAND_DISPLAY" --idle-time=0 "${@:2}" &
    server=$!
    trap stop_weston EXIT
    for i in {1..100}; do
        if test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"; then return; fi
        kill -0 "$server"
        sleep 0.1
    done
    echo "Weston failed to create $WAYLAND_DISPLAY" >&2
    exit 1
}

# Limit each test executable, leaving Cargo time to build on a cold runner.
live_test() {
    local log="$XDG_RUNTIME_DIR/client.log" status
    echo "Running Wayland test ($RWG_BACKEND): $*"
    WAYLAND_DEBUG=client cargo test --locked -p rwg-linux \
        --config 'target."cfg(unix)".runner="timeout --verbose --kill-after=5s 30s"' \
        "$@" 2>"$log" || {
        status=$?
        tail -n 100 "$log" >&2
        return "$status"
    }
    grep '^Wayland frames ' "$log" || true
}

# Kiosk forces a size different from the one requested before the first swap.
start_weston kiosk-shell.so --no-config
RWG_BACKEND=wayland live_test --no-default-features --features wayland --lib \
    first_swap_attaches_the_configured_buffer -- --ignored
stop_weston

# Weston 14 kiosk can withhold frame callbacks from the covered window.
# Both windows need to remain visible for the frame and remote wake tests.
cat >"$XDG_RUNTIME_DIR/weston.ini" <<'INI'
[shell]
panel-position=none
animation=none
startup-animation=none
[input-method]
path=
INI
WAYLAND_DISPLAY=rwg-desktop
start_weston desktop-shell.so --config="$XDG_RUNTIME_DIR/weston.ini"
RWG_BACKEND=wayland live_test --no-default-features --features wayland --test wayland
RWG_BACKEND=auto RWG_LIVE_WAYLAND=1 live_test --test wayland
