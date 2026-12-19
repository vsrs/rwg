# Yards with rwg

Two implementations of the [desktop comparison workload](https://github.com/HeyVasily/rust-desktop-comparison/blob/de1603be20929b3b9d1545b1d401ba1da6e4e77d/docs/methodology.md)
share [one document](shared/page.html), [data and state reporting](shared/app.rs)
and [behavior tests](shared/tests.rs). All 100 project buttons stay in
the DOM. The filter and yard selector hide rows. Refresh increments a
local counter. There is no backend, network traffic or polling timer.

| Package | Controller | Scripting engine |
| --- | --- | --- |
| yards-rust | [Rust callbacks](rust/src/controller.rs) | None |
| yards-js | [JavaScript](js/src/controller.js) | QuickJS via rwg/script |

## Build and test

Run from the root of the rwg repository on Windows with Rust MSVC
and the Visual Studio C++ build tools installed. Keep the directory
layout so Cargo can resolve the engine crates.

```powershell
powershell.exe -NoProfile -File site/examples/desktop-comparison/build.ps1 -Test
Get-ChildItem target/release/yards-*.exe | Select-Object Name, Length
```

The script runs the tests, checks for identical PNGs in each theme under
`target/shots` and builds each package separately with the lockfile. A single workspace
build would unify the script feature across both packages. The script
checks for rwg-script and QuickJS in the normal dependency graphs and
saves those graphs in `target/desktop-comparison/build`.

Open `target/release/yards-rust.exe` and `target/release/yards-js.exe`
one at a time. Set `$env:COMPARISON_STATE_LOG = '1'` before launching
to see the current selection, filter length, match count, first visible
project, focus and snapshot number on stdout.

1. Choose yard-04. The list shows ten projects and selects project-031.
2. Select project-034 and return to All projects. The details stay on
   project-034. Scroll the list with the wheel.
3. Press Ctrl+F. Type 099 in the focused field. Only project-099 remains
   and the details still show project-034.
4. Press Ctrl+F again and type 07. There are eleven matches starting
   with project-007. Press Ctrl+F, Backspace and Tab to reset the filter
   and move focus out of the editor.
5. Click Refresh twice. The snapshot number reaches 2.

Close both windows before measuring.

## Measure on Windows

Use an interactive desktop and Python 3.13. The runner verifies the
SHA-256 hashes of the [upstream probe](https://github.com/HeyVasily/rust-desktop-comparison/blob/de1603be20929b3b9d1545b1d401ba1da6e4e77d/tools/native_probe.py)
and its helper before starting a process.

```powershell
python -m pip install psutil==7.2.2 Pillow==12.1.1
$ErrorActionPreference='Stop'
$rev = 'de1603be20929b3b9d1545b1d401ba1da6e4e77d'
$probe = "target/desktop-comparison/probe-$rev"
New-Item -ItemType Directory -Force -Path $probe | Out-Null
foreach ($file in 'native_probe.py','desktop_probe.py') {
    Invoke-WebRequest -UseBasicParsing -Uri "https://raw.githubusercontent.com/HeyVasily/rust-desktop-comparison/$rev/tools/$file" -OutFile "$probe/$file"
}
python site/examples/desktop-comparison/measure.py $probe
```

Allow about 17 minutes. Leave the clients visible and untouched, with the
pointer outside the list. The default order is Rust/JS, JS/Rust, Rust/JS.
Each fresh process runs a diagnostic (5 seconds to settle, 10 one-second
intervals), then settles for 30 seconds before 120 one-second intervals.
The runner checks the 960 x 640 logical client, initial state, sample
count, cleanup and PNG consistency. Inspect the images for occlusion
even if all frames match. Each invocation writes logs, images and raw
outcomes under `target/shots/desktop-comparison/<timestamp>`.
Use `--output <directory>` to choose a new directory for the run.

Use `--quick` for the diagnostic alone, `--pairs 1` for one complete
pair or `--driver rust` or `--driver js` for one controller.
The full `summary.json` reports medians of the per-run medians.
Private working set is process-family USS. Total working set includes
shared pages. CPU uses one logical core as 100%. The [recorded series](windows.json)
contains the six runs used in the article. Its hashes identify the measured
files and can change on a rebuild.

This runs the upstream `legacy-ui-only` profile. The tests use an
isolated clipboard and render each theme off screen.
The [desktop integration checks](https://github.com/HeyVasily/rust-desktop-comparison/blob/de1603be20929b3b9d1545b1d401ba1da6e4e77d/docs/desktop-integration.md)
also change the system appearance and overwrite the system clipboard.
Reserve those checks for a disposable session. This runner leaves them off.

## Windows CI

The [Windows benchmarks workflow](../../../.github/workflows/windows-benchmarks.yml)
runs `build.ps1 -Test` and `measure.py` with `--quick` on pushes and pull
requests. To repeat the full comparison, run the workflow manually.
It uses `--pairs 3` and the same pinned upstream scripts. CI samples
the two selected rows and the Refresh button to detect covered windows.
This check can miss partial overlaps.

See the job summary for EXE bytes, private and total working set in MiB
and missed sample intervals. A successful job keeps only `summary.json`
as a downloadable artifact for 14 days. The measurements have no size
or memory thresholds. The separate engine benchmark enforces its budget.
