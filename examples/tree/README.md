# Native trees

<img src="../../site/public/gallery/tree.png" width="800" alt="A project tree alongside a virtual tree of numbered folders">

`cargo run -p rwg-example-tree` shows authored HTML and a virtual tree with
1000 folders of 1000 files each. The Rust worker supplies children only when
requested; names are edited with real native inputs. No script is enabled.

`cargo run -p rwg-example-tree --features script -- --js` uses the equivalent
JS provider. Both variants support range snapshots, stable-ID reveal, branch
invalidation, variable row heights and native accessibility.

Type a numeric source ID to search. F2 edits a file name. Enter submits and
Escape cancels. Refresh retains compatible DOM items and selected identities.
See the [tree implementation](../../crates/rwg-engine/src/tree.rs).
