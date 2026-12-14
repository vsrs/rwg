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

The [CI workflow](.github/workflows/ci.yml) lists portable packages
tested headlessly on Linux. For [site](site/README.md) changes, test its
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

For native input checks, run `cargo run -p xtask -- gui-smoke` on an
idle desktop. The driver opens test windows and sends real input.
