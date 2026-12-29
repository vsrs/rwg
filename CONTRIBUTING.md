# Working on RWG

For a bug report, include the platform, Rust version, enabled Cargo features,
a minimal Rust and HTML example, expected behavior and actual behavior.
Please discuss proposed changes and contribution licensing with the
maintainer before submitting code. See [LICENSE.md](LICENSE.md).

## Verification

Run the following from the repository root on Windows or macOS:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo doc --workspace --no-deps
cargo run -p xtask -- check-features
```

On Linux, follow the [X11 setup guide](crates/rwg-linux/README.md). The
[CI workflow](.github/workflows/ci.yml) runs workspace tests, doctests and
live X11 checks on Ubuntu 22.04 and 26.04 with Xvfb and Openbox.
For [site](site/README.md) changes, test its
separate example workspace and build the documentation.

## Performance

```sh
cargo run -p xtask -- bench --no-save
cargo run -p xtask -- bench
cargo run -p xtask -- bench --check
```

The first command measures the current checkout without saving. The second
records the median of three runs under `target/` (override the directory
with `RWG_BENCH_DIR`). The last checks the committed
[budget](xtask/perf-budget.jsonl). Explain changes to the budget.

The [Windows benchmarks workflow](.github/workflows/windows-benchmarks.yml) checks
the same budget as Linux and measures the executable size and working
set of both [Yards builds](site/examples/desktop-comparison/README.md#measure-on-windows)
on a separate runner. Pushes to main or master and pull requests run the
quick diagnostic. Site-only changes are skipped unless they touch Yards.
Use **Run workflow** in GitHub Actions for the full three pairs.

For native input checks, run `cargo run -p xtask -- gui-smoke` on an
idle desktop. The driver opens test windows and sends real input.

## Releasing to crates.io

From the repository root on Windows or macOS, run either command to
rehearse a release without uploading any packages.

```sh
cargo xtask release
cargo xtask release --dry-run
```

Every run uses `curl` to check the four fork versions in the crates.io
index. Cargo takes published versions from crates.io and stages unpublished
forks alongside the workspace crates in a temporary registry. By default,
the rehearsal builds the README example, checks the optional macros and
builds the other platform's AccessKit adapter.

When changing a published fork, bump its package version and update the
exact dependency requirement and lockfiles. A local path build can see
new APIs that the published version lacks. Run the full rehearsal before
publishing.

To publish, authenticate with crates.io, start with a clean checkout and
pass the exact workspace version.

```sh
cargo xtask release --publish 0.1.2
```

After the rehearsal, xtask uses `curl` to check the crates.io index and
publishes missing fork versions in this order.

1. `rwg-rquickjs-sys`
2. `rwg-rquickjs`
3. `rwg-accesskit-windows`
4. `rwg-accesskit-macos`

Finally, `cargo publish --workspace` handles dependency order for the
workspace members. The task passes `--exclude` for each version already
available on crates.io and skips the workspace command if none remain.
Cargo skips the examples, `xtask` and `rwg-logview` because they set
`publish = false`.

When crates.io rate-limits an upload, the task waits until the retry
time reported by the registry (ten minutes if unavailable), plus five
seconds. It then checks the index again and continues with the remaining
packages. Keep the checkout clean and on the same commit while it waits.

After an interruption, rerun the same command from the original commit.
If the full rehearsal already passed, you can skip the README build and
the optional feature check on subsequent runs.

```sh
cargo xtask release --publish 0.1.2 --skip-consumer-build
```

`--skip-consumer-build` also works with `--dry-run`. Packaging, exact
dependency checks and the cross-target AccessKit build still run.
The task checks the index for each exact version and retries transient
lookup failures up to three times. A yanked version or a failed lookup
after retries stops the release. No local progress file is required.

## Contributor License Agreement

RWG is distributed under both noncommercial and commercial
licensing terms.

Before your contribution can be accepted, you must agree to
the [Contributor License Agreement](CLA.md).

You retain copyright ownership of your contributions.
