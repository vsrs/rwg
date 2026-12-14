---
title: Trees and lazy loading
description: Build an accessible project navigator, customize its hit targets and load large branches on demand.
---

Start with a nested list for a small project navigator. If directories come from disk or a service, keep the same interaction model and supply the children as they become available.

## An authored tree

Enable `tree` with `cargo add rwg --features tree`. Put the following list in the page from [Your first window](/getting-started/first-window/). The outer list owns selection. Each nested list belongs to the item directly above it.

```html
<ul type="tree" aria-label="Project" selection="multiple">
  <li key="project" expanded>
    <span role="label">Project</span>
    <ul>
      <li key="src">
        <span role="label">src</span>
        <ul><li key="lib"><span role="label">lib.rs</span></li></ul>
      </li>
      <li key="manifest"><span role="label">Cargo.toml</span></li>
    </ul>
  </li>
</ul>
```

Focus the tree with Tab. Move to src with Down and press Right to expand it. Left collapses a branch or moves back toward its parent. With multiple selection, try Shift for a range and Ctrl when toggling individual rows. Keep a visible focus indication when overriding the [built-in theme](/css/compatibility/).

## Choose what a click means

Run `cargo run -p rwg-example-tree` from the repository root. Switch between the compact, branch and guide styles. The [example CSS](https://github.com/vsrs/rwg/blob/main/examples/tree/ui/main.html) sets these properties independently.

```css
ul[type=tree].compact {
  tree-selection-area: label;
  tree-hit-area: label;
  tree-expand-trigger: content-click;
}
ul[type=tree].classic { tree-lines: branches; }
ul[type=tree].editor { tree-lines: guides; }
```

The selection area controls the highlight. The hit area controls where a click targets the item. The expansion trigger decides whether clicking content opens a branch. Lines show the hierarchy. Try clicking the label and then the blank space beside it, especially when an item also contains a button or field.

## Request children on demand

The `vtree` feature enables `tree` and adds asynchronous sources. In the example the second tree represents 1,000 folders with 1,000 files each. The source supplies data only as requested. Its templates give each kind of item a label and, for files, an editable name.

```html
<ul type="tree" id="files" aria-label="Virtual files" selection="multiple">
  <template id="folder">
    <li aria-labelledby="name"><span id="name" role="label" field="name"></span></li>
  </template>
  <template id="file">
    <li aria-labelledby="name">
      <span id="name" role="label" field="name" editable></span>
    </li>
  </template>
</ul>
```

The full example also defines a detail template for taller rows. Bind the [Files source](https://github.com/vsrs/rwg/blob/main/examples/tree/src/source.rs) after loading the corresponding templates.

```rust
let root = doc.query("#files").unwrap();
let tree = doc.bind_tree(root, Files::default()).unwrap();
```

- **Expand.** The source forwards a children request to its worker. Send results through the attached sink and keep the UI thread available for other branches.
- **Reveal.** A stable item ID lets the source locate a file before its ancestors have been opened. Click Reveal last file to exercise `tree.reveal(doc, ItemId(1_000_001_000))`.
- **Refresh.** Use `tree.invalidate_children(doc, Parent::Root)` to request fresh children. Keep IDs stable for unchanged items so the tree can retain their selection.
- **Edit.** Select a file and press F2. Enter submits a name and Escape cancels. Click Refresh branch and check which item remains selected.

The default example uses Rust without script. Run `cargo run -p rwg-example-tree --features script -- --js` to compare the [script provider](https://github.com/vsrs/rwg/blob/main/examples/tree/ui/script.html). Run `cargo test -p rwg-example-tree --features script --test native` to verify that both paths reveal the last file and expose its label in the accessibility tree.
