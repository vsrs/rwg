# Third-party notices

The following bundled components retain their upstream terms.

| Component | Origin and license |
| --- | --- |
| [rwg-rquickjs](crates/rwg-rquickjs) and [rwg-rquickjs-sys](crates/rwg-rquickjs-sys) | [rquickjs](https://github.com/DelSkayn/rquickjs), [MIT](crates/rwg-rquickjs/LICENSE) and [sys MIT](crates/rwg-rquickjs-sys/LICENSE) |
| [QuickJS-ng](crates/rwg-rquickjs-sys/quickjs) with RWG JSX support | [QuickJS-ng](https://github.com/quickjs-ng/quickjs), [MIT](crates/rwg-rquickjs-sys/quickjs/LICENSE) |
| WASI headers and libc archive | [wasi-libc provenance and notices](crates/rwg-rquickjs-sys/vendor/wasi-libc/NOTICE.md) |
| [Windows](crates/rwg-accesskit-windows) and [macOS](crates/rwg-accesskit-macos) accessibility adapters | The AccessKit contributors, [MIT](crates/rwg-accesskit-windows/LICENSE-MIT) or [Apache-2.0](crates/rwg-accesskit-windows/LICENSE-APACHE) |

The two AccessKit adapter READMEs describe local changes. Cargo and npm also
resolve dependencies listed in [Cargo.lock](Cargo.lock), the site's
[Cargo.lock](site/examples/Cargo.lock) and [package-lock.json](site/package-lock.json).
Review the notices for the dependencies and assets included in your build
when distributing an application.
