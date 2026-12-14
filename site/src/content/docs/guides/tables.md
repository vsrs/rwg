---
title: Tables and virtual rows
description: Lay out a table with merged headers, then connect a large list of records to a Rust data source.
---

Use a table when the headings and all rows need to agree on column widths. Start with ordinary cells. Move to a virtual body when retaining every row in the document would be expensive.

## Start with three records

Enable the optional `table` feature with `cargo add rwg --features table`. It enables [grid](/guides/grid/) and works without scripting. Put this markup in the page from [Your first window](/getting-started/first-window/).

```html
<style>
  th, td { padding: 6px 12px; border: 1px solid #8794a8; }
  th { text-align: left; }
</style>
<table>
  <thead>
    <tr><th rowspan="2">Group</th><th colspan="2">Details</th></tr>
    <tr><th>Value</th><th>State</th></tr>
  </thead>
  <tbody>
    <tr><td rowspan="2">Alpha</td><td>First</td><td>Ready</td></tr>
    <tr><td>Second</td><td>Ready</td></tr>
    <tr><td>Beta</td><td>Third</td><td>Waiting</td></tr>
  </tbody>
</table>
```

The first header occupies two rows. Details spans the two columns to its right. Alpha also occupies two rows, so the second record starts with its value. Adding an empty cell there would shift the rest of the row.

Try the same page in a build without `table`. The table elements use block layout and the columns no longer line up. The [display reference](/css/layout-properties/#block-and-positioning) lists the optional CSS roles. Enabling them does not add support for every browser table property, including `table-layout`.

## Connect a virtual body

Run `cargo run -p rwg-example-table` from the repository root. The upper table contains ordinary rows. The lower one draws from 100,000 records. Scroll a few screens, click a sortable heading, and try filtering for a value outside the initial viewport.

The [example markup](https://github.com/vsrs/rwg/blob/main/examples/table/ui/main.html) places the second table in a bounded scroll area. Its templates describe a single record and a pair of adjacent records that share a group.

```html
<div style="height: 280px; overflow: auto">
  <table id="records" selection="multiple">
    <template id="normal">
      <td field="group" header="Group" sortable resizable></td>
      <td field="value" header="Value" sortable editable resizable></td>
    </template>
    <template id="pair">
      <tr><td field="group" rowspan="2"></td><td field="value"></td></tr>
      <tr><td field="value"></td></tr>
    </template>
    <tbody virtual></tbody>
  </table>
</div>
```

The field names must match the source schema. In the [Rust setup function](https://github.com/vsrs/rwg/blob/main/examples/table/src/lib.rs), bind the source after loading the HTML and keep the returned handle for queries.

```rust
let node = doc.query("#records").expect("example table");
let table = doc
    .bind_table(node, Records::new(100_000))
    .expect("valid table templates");
```

## Handle a changing viewport

The [Records implementation](https://github.com/vsrs/rwg/blob/main/examples/table/src/source.rs) advertises which columns can be sorted, searched, filtered or edited. It receives a sink on attachment and forwards row requests to a worker.

1. Give each record a stable `RowId`. A sort changes its position while the ID keeps identifying the same record.
2. Apply the query to the full data set before taking the requested range. Sorting only the current screen would give a different order each time the user scrolls.
3. Return rows through the sink using the original request information. A second scroll or filter can issue another request while the first is still running.
4. Use the handle for searches and edits. In the example, select a Value cell and press F2. Enter commits the change and Escape cancels it.

Run `cargo test -p rwg-example-table --test native` to check the worker and merged rows. The test also checks that the live body contains only a bounded subset of the records. Counting DOM rows gives the size of that subset, not the size of the data set.
