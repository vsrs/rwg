---
title: Carets and selections
description: Style the caret, overwrite state and selected text shared by single-line inputs and multiline textareas.
---

Text-like `<input>` elements and `<textarea>` share the same caret and selection styling. Caret properties are inherited, so an application can set defaults on a form or page and override individual fields.

## Style the caret

```css
input, textarea {
  caret-color: #aeafad;
  caret-blink-time: 400ms;   /* on, then off, each this long */

  &:overwrite {
    caret-shape: block;
    caret-foreground: #1e1e1e; /* character under the block */
  }
}
```

Insert toggles overwrite mode for a field. The `:overwrite` state and script's `element.overwrite` expose it, so the replacement caret can have its own shape and color. During IME composition the caret is always a bar.

A caret can also blink from keyframes:

```css
@keyframes blink { 50% { caret-color: transparent; } }
input, textarea {
  &:focus {
    caret-animation: manual;
    animation: blink 1s step-end infinite;
  }
}
```

The engine only wakes for the two steps of this animation. A key, click or edit starts it over from 0%, so the caret is visible while typing. This restart is an rwg extension; browsers leave a `manual` caret entirely to the author.

## Style the selection

```css
input, textarea {
  &::selection {
    background-color: #264f78;
  }
}

:root ::selection { background-color: #0a58ca55; }
```

`::selection` colors selections in single-line inputs, textareas and the log view. Only its `background-color` is used: selected text keeps its own colors and highlighting. It is matched like any selector - `#name::selection`, `textarea:focus::selection`, or a class on an ancestor - and follows themes and media queries.

Without an author rule, the UA stylesheet supplies a platform selection color. A field shows its selection while focused. When focus moves to another control, the selection is retained but hidden and appears again when the field regains focus. While the window is inactive, the default selection becomes muted; `body:window-inactive ::selection { ... }` overrides it.

The complete caret property reference is in [Interaction and scrolling](/css/interaction/). Selection APIs are listed in [DOM API](/script/dom-api/#control-state); multiline editing, highlighting and marks are covered by [Multiline text editor](/guides/text-editor/).
