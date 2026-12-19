"""Run the original Windows UI-only comparison locally, with no OS setting changes."""

import argparse
import hashlib
import json
from pathlib import Path
import statistics
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[3]
REVISION = "de1603be20929b3b9d1545b1d401ba1da6e4e77d"
HASHES = {
    "native_probe.py": "99168439e9fa6e7bc6f488bb1799835c09438d0747d734d7b09b522d0bd37a77",
    "desktop_probe.py": "aa0dc9f899be26bd15190972cfedb040b389ce924375cb55550924f7724ca705",
}
READY = ("COMPARISON_STATE filter_len=0 matches=100 selected=project-001 "
         "snapshot=0 editor_focused=0 first_visible=project-001")
APPS = {"rust": "Yards - rwg Rust", "js": "Yards - rwg JS"}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def measure(probe, out, driver, quick):
    executable = ROOT / "target/release" / f"yards-{driver}.exe"
    fingerprint = digest(executable)
    command = [sys.executable, str(probe / "native_probe.py"),
               "--name", f"rwg_{driver}", "--title", APPS[driver],
               "--executable", str(executable), "--logical-size", "960", "640",
               "--output", str(out)]
    phase = "diagnostic" if quick else "comparison"
    if not quick:
        command.append("--comparison")
    print(f"Starting {out.name} ({phase})", flush=True)
    subprocess.run(command, check=True)
    result = json.loads((out / "outcome.json").read_text(encoding="utf-8"))
    lines = (out / "application.log").read_text(encoding="utf-8").splitlines()
    states = [s for s in lines if s.startswith("COMPARISON_STATE ")]
    if not states or any(s != READY for s in states):
        raise RuntimeError(f"Unexpected fixture state in {out}")
    if (result["status"] != phase + "_passed" or result["cleanup_status"] != "clean"
            or result["measurement_profile"] != "legacy-ui-only"):
        raise RuntimeError(f"Invalid measurement in {out}")
    samples = result["phases"][phase]["summary"]
    if samples["sample_intervals"] != (10 if quick else 120):
        raise RuntimeError(f"Incomplete sampling in {out}")
    frames = [out / f"{name}{suffix}.png"
              for name in result["phases"] for suffix in ("", "-end")]
    stable = len({digest(frame) for frame in frames}) == 1
    if not stable:
        print(f"WARNING: client captures differ in {out}. Check for occlusion.", flush=True)
    row = dict(run=out.name, driver=driver, exe_bytes=executable.stat().st_size,
               sha256=fingerprint, private_mib=samples["family_primary_mib"]["median"],
               ws_mib=samples["family_rss_mib"]["median"],
               cpu_pct=samples["observed_cpu_percent_one_core"],
               missed=samples["missed_sample_intervals"], captures_match=stable)
    print(row, flush=True)
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("probe", type=Path, help="directory with the two upstream scripts")
    parser.add_argument("--output", type=Path, help="new directory for this run's results")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--quick", action="store_true", help="one diagnostic per binary")
    mode.add_argument("--pairs", type=int, default=3, choices=(1, 2, 3),
                      help="number of full runs per binary (default 3)")
    parser.add_argument("--driver", choices=APPS)
    args = parser.parse_args()
    if sys.platform != "win32":
        parser.error("this runner reports Windows private working set")
    for filename, expected in HASHES.items():
        if digest(args.probe / filename) != expected:
            parser.error(f"unexpected {filename}, use upstream revision {REVISION}")
    out = args.output or ROOT / "target/shots/desktop-comparison" / time.strftime("%Y%m%d-%H%M%S")
    out.mkdir(parents=True)
    print(out, flush=True)
    drivers = [args.driver] if args.driver else list(APPS)
    rows = []
    for index in range(1 if args.quick else args.pairs):
        for driver in (drivers[::-1] if index % 2 else drivers):
            rows.append(measure(args.probe, out / f"{index+1}-{driver}", driver, args.quick))
    medians = {}
    for driver in drivers:
        group = [r for r in rows if r["driver"] == driver]
        if len({r["sha256"] for r in group}) != 1:
            raise RuntimeError("executable changed during measurement")
        medians[driver] = {k: statistics.median(r[k] for r in group)
                           for k in ("private_mib", "ws_mib", "cpu_pct")}
    report = dict(profile="legacy-ui-only", diagnostic_only=args.quick,
                  probe_revision=REVISION, runs=rows, medians=medians)
    (out / "summary.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    if not all(row["captures_match"] for row in rows):
        sys.exit("Captures changed. Inspect the PNGs before using summary.json.")
    print(medians)


if __name__ == "__main__":
    main()
