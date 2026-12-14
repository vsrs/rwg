#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "$0")" && pwd)"
repo_root="$(cd "$script_dir/../../.." && pwd)"
output="${1:-$repo_root/book/public/images/project-launcher-mac.png}"
helper="$repo_root/target/project-launcher-window-id"
shot="$repo_root/target/shots/project-launcher-macos.png"

cd "$repo_root"
mkdir -p "$(dirname "$output")" "$(dirname "$shot")"

cargo build -p rwg-example-project-launcher
swiftc -O "$script_dir/window-id.swift" -o "$helper"

"$repo_root/target/debug/project-launcher" &
app_pid=$!

cleanup() {
  kill "$app_pid" 2>/dev/null || true
  wait "$app_pid" 2>/dev/null || true
}
trap cleanup EXIT

window_id=""
for _ in {1..50}; do
  if window_id="$($helper "$app_pid" 2>/dev/null)"; then
    break
  fi
  sleep 0.1
done

if [[ -z "$window_id" ]]; then
  echo "Could not find the project launcher window." >&2
  exit 1
fi

screencapture -x -o -l"$window_id" "$shot"

profile="/System/Library/ColorSync/Profiles/sRGB Profile.icc"
if [[ -f "$profile" ]]; then
  sips --matchTo "$profile" "$shot" --out "$output" >/dev/null
else
  cp "$shot" "$output"
fi

echo "Wrote $output"
