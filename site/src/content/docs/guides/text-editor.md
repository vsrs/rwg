---
title: Multiline text editor
description: Edit multiline text with textarea, style its lines and caret, highlight syntax from JavaScript, add marks and inline widgets, fold ranges and show line numbers.
---

`<textarea>` is a multiline plain-text editor:

- it lays out lines needed for display, navigation and accessibility,
  reusing cached layouts;
- it supports selection, the clipboard, undo/redo and IME composition;
- its lines can be highlighted and decorated through CSS classes that
  your code assigns.

The text itself is never rich: styling is a view of plain text.

The control retains the complete text, line indexes, highlighting metadata
and edit history. Visited line layouts stay cached until invalidated;
scrolling them out of view does not evict them. Memory use therefore grows
with the text, line count, cached layouts and edit payloads. Undo keeps up
to 100 steps, with edits possibly coalesced into one step; large insertions
or deletions can retain substantial text within that count.

```html
<textarea id="notes" rows="12">First line
Second line</textarea>
```

The element's content is the initial text. Entities are decoded; nested tags are not parsed.

## Read and change the text

```js
const notes = document.querySelector("#notes");
notes.on("input", () => console.log(notes.value.length));
notes.value = "Replaced\ntext";
```

| Member | Meaning |
| --- | --- |
| `value` | The whole text, lines separated by `\n`. Assignment replaces it and clears undo; it is not a user edit and fires no `input`. |
| `selectionStart`, `selectionEnd`, `selectionDirection` | The selection, in UTF-16 units like JavaScript strings. |
| `setSelectionRange(start, end, direction)`, `select()` | Select programmatically. |
| `setRangeText(text, start, end)` | Replace a range (the selection when omitted) as one undoable edit. |
| `version` | A number that changes with every edit; used for marks below. |
| `overwrite` | `true` while typing replaces characters (see the Insert key). |

The value is not mirrored to a `value` attribute: read `.value`.

## Keyboard

The single-line editor's keys work here too (see [Forms and controls](/html/forms/)). In addition:

| Keys | Result |
| --- | --- |
| Up / Down | Move by visual row, keeping the column. |
| Page Up / Page Down | Move by a screen. |
| Home / End | Start / end of the visual row. |
| Ctrl+Home / Ctrl+End | Start / end of the text. |
| Enter | Insert a line break. |
| Insert | Switch between inserting and overwriting. |
| Tab | Moves focus, as in browsers. With the rwg property `tab-key: insert` it works as in a code editor: Tab types a tab, or indents every line of a multi-line selection; Shift+Tab outdents them (a tab, or up to `tab-size` spaces). `tab-key: spaces` does the same with spaces: Tab fills up to the next tab stop, an indent is `tab-size` spaces. Ctrl+Tab then moves focus, unless the application takes it. |
| Ctrl+Z after Enter | A line break is an undo step of its own. |

A selecting drag that leaves the field keeps scrolling while the pointer is held outside it. The speed grows with the distance.

## Wrapping, tabs and long words

```css
textarea { white-space: pre-wrap; overflow-wrap: break-word; tab-size: 4; }
```

- **Long lines wrap** to the content width. Add the `wrap="off"`
  attribute for horizontal scrolling instead.
- **Long words.** A word with no spaces that fits no line, such as a URL
  or a hash, is cut between characters (`overflow-wrap: break-word` is the
  default for `textarea`). Use `overflow-wrap: normal` to keep it whole,
  or `word-break: break-all` to fill every row to its end.
- **Tabs** reach `tab-size` stops: 8 spaces by default, or a length.

## Caret and selection

A textarea uses the same caret, overwrite state and `::selection` styling as a single-line text field. See [Carets and selections](/guides/carets-and-selections/) for the shared properties and examples.

## Highlight syntax

A highlighter turns one line's text, and the state the previous line left, into that line's classes. Write it in JavaScript or, in a native host, in Rust.

### From JavaScript

Assign a function to the textarea's `highlighter`:

```js
const keywords = /\b(fn|let|if|else|return)\b/g;
notes.highlighter = (text, inComment) => {
  const runs = [];
  for (const m of text.matchAll(keywords)) {
    runs.push([m.index, m.index + m[0].length, "keyword"]);
  }
  const line = text.startsWith("#") ? "heading" : null;
  return { runs, line, state: inComment };
};
```

What it returns:
- **`runs`** are `[from, to, "classes", tip?]` in UTF-16 offsets within the
  line. `tip` is a hover tooltip.
- **`line`** is the classes of the whole line.
- **`state`** is any JSON value carried to the next line.

### From Rust

Implement `rwg::highlight::Highlighter` and set it on the textarea, once its document is ready:

```rust
use rwg::highlight::{Highlighter, HlRun, LineStyle};

const KEYWORDS: &[&str] = &["fn", "let", "if", "else", "return"];

struct Notes;

impl Highlighter for Notes {
    type State = bool; // inside a comment, as `inComment` above

    fn start(&self) -> bool {
        false
    }

    fn line(&self, text: &str, in_comment: &bool, out: &mut LineStyle) -> bool {
        // whole words: a run of letters, digits and `_`
        let mut word = None;
        for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
            match (word, c.is_alphanumeric() || c == '_') {
                (None, true) => word = Some(i),
                (Some(at), false) => {
                    if KEYWORDS.contains(&&text[at..i]) {
                        // byte offsets, not UTF-16
                        out.runs.push(HlRun::new(at..i, "keyword"));
                    }
                    word = None;
                }
                _ => {}
            }
        }
        if text.starts_with('#') {
            out.class = Some("heading".into());
        }
        *in_comment
    }
}

rwg::Window::builder()
    .html(PAGE)
    .on_ready(|_window, doc| {
        if let Some(notes) = doc.query("#notes") {
            doc.set_highlighter(notes, Notes);
        }
    })
    .open();
```

- **`start`** is the state before the first line; **`line`** styles one line and returns the state at its end. The state is any `Clone + PartialEq` type.
- **Runs** are byte ranges of the line (`HlRun::new(range, "classes")`, `.with_tip(..)` for a tooltip); `out.class` is the line's classes. `out.widgets` puts inline widgets in the line, as marks do.
- **One highlighter per textarea:** a Rust one replaces a script one, and the other way round.
- **It runs natively**, without a call into JavaScript per line: the choice for long documents. `examples/editor` highlights Rust-like code this way.

### Style the classes

```css
textarea line.heading { font-weight: 700; }
textarea run.keyword { color: #569cd6; }
textarea run.error { text-decoration: underline wavy #f14c4c; }
```

How the editor runs a highlighter, from either language:
- **After an edit** it re-highlights from the changed line, and stops at
  the first line whose ending state is unchanged. A multi-line comment
  therefore re-highlights only what it affects.
- **In batches** between frames, so a long document doesn't block typing.

`textarea line.<class>` and `textarea run.<class>` are [virtual parts](/native/virtual-parts/): style them with ordinary CSS, including themes and media queries. Runs inherit from their line.

## Marks and inline widgets

Marks decorate text that your code analyses: diagnostics, search hits, folds. They are kept in named layers and follow later edits. Set them from JavaScript or, in a native host, from Rust.

### From JavaScript

```js
const v = notes.version;
notes.setMarks("lint", v, [
  { from: 4, to: 9, class: "error", tip: "unused variable" },
  { at: 12, widget: { class: "hint", text: ": i32" } },
  { from: 20, to: 48, widget: { class: "fold", text: "{...}" } },
]);
```

- **Three kinds of mark:**
  - `{ from, to, class, tip }` styles a range;
  - `{ at, widget }` inserts a box at a position;
  - `{ from, to, widget }` shows a box instead of a range.
- **Offsets** are UTF-16, as everywhere in script.
- **Layers.** `setMarks` replaces a layer; `clearMarks(layer)` removes it.
- **A widget** is a styled box (`textarea inline.<class>`) with optional
  text and tip. It can also be a real element or a JSX node:
  `{ at, widget: <span class="chip">review</span> }`. That element
  receives its own events.

### From Rust

The same marks, on the `Document`:

```rust
use rwg::highlight::{Mark, Widget};

let v = doc.textarea_version(notes);
doc.set_marks(notes, "lint", v, vec![
    Mark::style(4..9, "error").tip("unused variable"),
    Mark::insert(12, Widget::class("hint").text(": i32")),
    Mark::replace(20..48, Widget::class("fold").text("{...}")),
]);

doc.clear_marks(notes, "lint");
```

- **Kinds:** `Mark::style(range, "classes")`, `Mark::insert(at, widget)`,
  `Mark::replace(range, widget)`; `.tip(..)` adds a tooltip,
  `.inclusive(start, end)` lets text typed at an edge join the range.
- **Offsets** are bytes of the text, as in a Rust highlighter.
- **A widget** is `Widget::class("..")` with `.text(..)` and `.tip(..)`,
  or `Widget::element(node)` for a real element of the document.
- **Off the UI thread.** An analysis can run on a background thread
  against the text of version `v`, then post its marks back to the UI
  thread with that `v` (see [Background work](/native/background-work/)).

### Style and keep them

```css
textarea run.error { text-decoration: underline wavy #f14c4c; }
textarea inline.hint { color: #888888; font-style: italic; }
textarea inline.fold {
  padding: 0 4px;
  border-radius: 3px;
  background-color: #3a3d41;
}
```

- **Folding.** A replacement that spans lines folds them, from either
  language.
- **Version.** Pass the version the marks were computed against
  (`notes.version`, `doc.textarea_version`). If the text changed since,
  the editor moves them through the edits made in between; a version too
  old to map is reported to the diagnostics, and the layer stays as it
  was.

## Line numbers

```css
textarea gutter {
  display: block;
  color: #6e7681;
  padding: 0 10px 0 4px;
  border-inline-end: 1px solid #333333;
  margin-inline-end: 3px;
}
```

The gutter is hidden by default. Its width follows the number of digits. Its inline-end margin is the gap before the text, and its inline-end border separates it from the text: that side is the right in a left-to-right textarea and the left in a right-to-left one, whose gutter is on its right. A folded block shows the number of its first line.

## Limits

- Plain text only: no rich-text model or `contenteditable`.
- No built-in find/replace or multiple carets.
- Word wrapping breaks at spaces and, with `overflow-wrap`, inside long
  words. There is no line breaking inside CJK text yet.

The repository's `examples/editor` combines a Rust-highlighted code pane with a JavaScript-highlighted Markdown pane. `examples/caret` shows caret styles.
