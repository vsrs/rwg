# rwg-accesskit-windows

rwg's copy of [`accesskit_windows`](https://github.com/AccessKit/accesskit)
0.35.2, the Windows adapter for [AccessKit](https://accesskit.dev/): it
exposes an AccessKit accessibility tree through the UI Automation API. The
code is upstream's, with one addition: an element's **access key** and its
**keyboard shortcut** reach UI Automation, so a screen reader announces
them. `rwg-win` depends on it by path (feature `a11y`), and its code reads
`rwg_accesskit_windows::Adapter`.

## Why a copy

AccessKit's tree carries both properties already (`Node::access_key`,
`Node::keyboard_shortcut`), and rwg fills them from a page's `accesskey`
and `aria-keyshortcuts`. The Windows adapter doesn't publish them: its
table of UI Automation properties has no `AccessKey` and no
`AcceleratorKey`, so a screen reader announces neither for a button the
page gave `accesskey="s"`. Nothing outside the adapter can add them: the
properties are answered inside its node provider, and a host only hands
UI Automation the adapter's root.

Upstream hasn't taken them yet, for a reason that holds for AccessKit and
not for rwg. The pull request exposing keyboard shortcuts on Linux
([AccessKit/accesskit#668](https://github.com/AccessKit/accesskit/pull/668))
stopped at the string's format: "some platforms may require a specific
format, so we have to decide which one we want from the user" - with a
platform-neutral key-and-modifiers type as the likely answer. AccessKit
serves toolkits that run one tree on every platform, so it has to settle
that before any adapter publishes the string.

rwg doesn't need to. An rwg application is written for the platforms it
runs on - even when there are several - and the page knows them, so the
string is the application's to write in the platform's format
(`aria-keyshortcuts="Control+S"`). This copy publishes both properties as
the application gave them, unchanged: UI Automation's `AccessKey` from
`Node::access_key`, `AcceleratorKey` from `Node::keyboard_shortcut`.
(`rwg-win`, the Windows host, writes an `accesskey` the Windows way before
the tree gets here: `Alt+` before a key that doesn't name Alt, since
that's how the key is pressed there.)

When upstream publishes them in a form rwg can use, `rwg-win` goes back to
the crates.io crate and this copy goes.

## The changes

All in `src/node.rs`, each marked with an `rwg:` comment:

- `NodeWrapper::access_key` and `NodeWrapper::keyboard_shortcut`: the
  node's strings, as given;
- `(UIA_AccessKeyPropertyId, access_key)` and
  `(UIA_AcceleratorKeyPropertyId, keyboard_shortcut)` in the `properties!`
  table, which also raises a property-changed event when either changes.

The manifest is rwg's: the package `rwg-accesskit-windows`, the library
`rwg_accesskit_windows`, upstream's dependencies (`accesskit` and
`accesskit_consumer` from crates.io), no dev-dependencies. Upstream's
tests (`src/tests`) are kept as they are; they need upstream's
dev-dependencies to run.

The crate is excluded from rwg's workspace members (root `Cargo.toml`): it
builds as a dependency, but the workspace's tests, clippy and rustfmt
leave upstream's code as it is.

## Updating to a new accesskit_windows

1. Copy the new version's `src` over this one's (`cargo` keeps it under
   `~/.cargo/registry/src/*/accesskit_windows-<version>`).
2. Re-apply the changes above in `src/node.rs` (search for `rwg:`).
3. Set the versions in `Cargo.toml` - this crate's, and `accesskit`,
   `accesskit_consumer` and `windows` as upstream's manifest asks - and the
   `accesskit` version `rwg-engine` uses to the same.
4. `cargo run -p xtask -- gui-smoke`: its UI Automation step reads a
   button's access key and shortcut.

## License

MIT OR Apache-2.0, as upstream: copyright the AccessKit contributors.
