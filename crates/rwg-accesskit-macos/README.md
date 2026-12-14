# rwg-accesskit-macos

rwg's copy of [`accesskit_macos`](https://github.com/AccessKit/accesskit)
0.27.1, the macOS adapter for [AccessKit](https://accesskit.dev/): it
exposes an AccessKit accessibility tree through `NSAccessibility`. The
code is upstream's with the corrections described below, including leaving
the view's class alone when the adapter no longer owns it. `rwg-mac` depends on it by
path (feature `a11y`), and its code reads
`rwg_accesskit_macos::SubclassingAdapter`.

## Why a copy

The `SubclassingAdapter` gives a view a runtime subclass carrying the
accessibility methods, and its `Drop` sets the view's class back to the
one it found. KVO gives an observed object a runtime subclass too, and
AppKit's Touch Bar support observes the first responder - rwg's page view.
When KVO's subclass came after the adapter's, `Drop` set the class back
*under* KVO: the class KVO's bookkeeping expects was gone, AppKit's
`removeObserver:forKeyPath:` threw, and AppKit ended the application.
In rwg that was a window closing (the adapter goes with the window),
now and then - whenever the Touch Bar had observed the view
(ADR-0251).

Here `Drop` undoes the subclass only while the view's class is still the
adapter's own. Otherwise the view keeps its class and the adapter's
associated object (the added methods still find their state); both go
when the view does. The change is in `src/subclass.rs`, marked `rwg:`.
A second change, in `src/node.rs` (also `rwg:`): a mixed checkbox's
value is 2, as `NSButton`'s mixed state reads, not `true` (checked).
Additional `rwg:` changes in `src/node.rs` expose HTML ids as AXIdentifier
(falling back to author_id), map SplitButton's class to AXMenuButton even
when disabled, and implement the formal ShowMenu action for Expand.
AXPress continues to invoke the primary action. Native gui-smoke checks
the identifiers, role, enabled state and both actions (2026-11-14).
Once the changes are upstream, `rwg-mac` can return to the crates.io crate.

## Updating to a new accesskit_macos

1. Copy the new version's `src` over this one's (`cargo` keeps it under
   `~/.cargo/registry/src/*/accesskit_macos-<version>`).
2. Re-apply the changes in `src/subclass.rs` and `src/node.rs` (search
   for `rwg:`).
3. Set the versions in `Cargo.toml` - this crate's, and `accesskit`,
   `accesskit_consumer` and the `objc2` crates as upstream's manifest
   asks - and the `accesskit` version `rwg-engine` uses to the same.
4. Check: `cargo test -p rwg-mac --features a11y` (its test of a view
   observed with KVO), and `cargo run -p xtask -- gui-smoke` (a modal
   window closed with a click).

## License

MIT OR Apache-2.0, as upstream: copyright the AccessKit contributors.
