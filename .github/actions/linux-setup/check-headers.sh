#!/usr/bin/env bash
# Compile against the installed headers without linking or building Rust.
set -euo pipefail
dpkg-query -W libc6-dev libglib2.0-dev libx11-dev libfontconfig-dev libharfbuzz-dev libfreetype-dev
echo "GIO $(pkg-config --modversion gio-2.0)"

native=crates/rwg-linux/src
compile() {
    local file=$1
    shift
    echo "Compiling $file $*"
    cc -Werror -O2 "$@" -c "$file" -o /dev/null
}

# Keep each bridge's include paths independent, as in the Cargo build scripts.
gio_flags=$(pkg-config --cflags gio-2.0)
text_flags=$(pkg-config --cflags fontconfig harfbuzz freetype2)
read -ra gio <<< "$gio_flags"
read -ra text <<< "$text_flags"
compile "$native/desktop.c" -DRWG_HAVE_GIO "${gio[@]}"
compile "$native/desktop.c"
compile "$native/portal.c" "${gio[@]}"
compile "$native/ime.c"
compile crates/rwg-linux-text/src/font.c "${text[@]}"
