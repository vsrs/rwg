---
title: Right-to-left text and layout
description: Lay out Hebrew and Arabic interfaces with dir and direction, mix scripts in one line, isolate user text with bdi, and use logical properties.
---

rwg lays out right-to-left interfaces: `dir="rtl"` on an element mirrors its layout, and text in Hebrew, Arabic and other right-to-left scripts reads in the right order, mixed with left-to-right words and numbers in the same line.

## Set the direction

Put `dir="rtl"` on the element, usually `<html>` for a whole window. It sets the CSS `direction`, which is inherited. The result is a settings card whose heading, text and list read from the right, tags run from the right, and a checkbox sits to the right of its caption.

In a right-to-left box:

- block children, flex items and grid columns start from the right;
- `text-align: start`, the default, aligns lines to the right;
- list markers and their indent are on the right, and `1.` reads `.1`;
- a container checkbox has its indicator on the right, and a `<select>` has its arrow on the left;
- a scroll container's vertical scrollbar is on the left, and its horizontal scroll starts at the right edge; a `<textarea>`'s too.

`direction: rtl` in CSS does the same as `dir="rtl"`, except that the attribute also isolates the element's text from its neighbours (below). `:dir(rtl)` selects by the nearest `dir` attribute.

## Mixed text in one line

The order of characters in a line follows the Unicode Bidirectional Algorithm implemented by rwg's platform text stack: a right-to-left word inside English text reads from the right, numbers and Latin words inside Hebrew read from the left, and punctuation goes where the surrounding direction puts it. Arabic letters join as they should.

Text from users, such as a name or a file name, can come in either direction. Wrap it in `<bdi>` so it doesn't rearrange the text around it. Typical cases include an Arabic name inside an English sentence, Hebrew words inside English, a paragraph with `dir="auto"` that starts in Hebrew, and `<bdo>` reversing a fixed string.

| Markup | Effect |
| --- | --- |
| `<bdi>...</bdi>` | Isolates its content; its direction comes from its first strong letter. |
| `dir="auto"` | The same for any element: the first strong letter of its text decides its direction. |
| `<bdo dir="rtl">...</bdo>` | Overrides: every character is laid out right to left, whatever its own direction. |
| `unicode-bidi` | The CSS behind them: `isolate`, `embed`, `bidi-override`, `isolate-override`, `plaintext`. |

## Logical properties

Write spacing and borders that follow the direction with logical properties. `margin-inline-start` is the left margin in a left-to-right element and the right margin in a right-to-left one:

```css
.item {
  padding-inline: 12px 4px;          /* start, end */
  border-inline-start: 3px solid #2f7d55;
  margin-block: 8px;                 /* top and bottom */
}
```

The `margin-`, `padding-`, `inset-` and `border-` families each take `-inline` / `-block`, with `-start` and `-end`. They work without right-to-left text too, as their left-to-right sides.

## Text fields

`<input>` and `<textarea>` edit right-to-left and mixed text. In a right-to-left field the text starts at the right, the caret moves the way the text reads, and a click lands on the character under the pointer. A selection that crosses a change of direction is highlighted in pieces, as in browsers. The arrow keys move the way they point: in a right-to-left field the right arrow goes back towards the start, and in mixed text each press moves the caret one character left or right on screen, never across a word where the direction changes. A `<textarea>`'s line numbers are on its right. With `dir="auto"`, an `<input>` takes its direction from the first strong letter of its value.

A right-to-left form shows a focused text field with its caret at the end, on the left, and a textarea whose lines start on the right, with line numbers on the right.

## Scroll positions

A right-to-left scroll container starts at its right edge, and its content overflows to the left. As in browsers, its `scrollLeft` is `0` at the start and negative as it scrolls left.

The page does the same when `<html>` (or, without it, `<body>`) is right to left: its vertical scrollbar is on the left, and a page wider than the window starts at its right edge and scrolls to the left.

## Not supported yet

- The window itself isn't mirrored: the title bar keeps its buttons on the right.
- `writing-mode` (vertical text).

Two Cargo features, both on by default, cover this page. `bidi` puts right-to-left text in the right order inside a line and lets fields edit it. `rtl` adds `direction`, `unicode-bidi` and `dir`, and turns `bidi` on. With only `bidi`, every element is left to right, but Hebrew or Arabic words in it still read correctly. Without either, a line keeps the logical order of its characters. Logical properties work in every build, as their left-to-right sides when there is no `rtl`.
