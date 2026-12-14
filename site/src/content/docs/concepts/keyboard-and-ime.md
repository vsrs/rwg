---
title: Keyboard and IME
description: The two input channels - key events versus committed text - IME composition, access keys, and shortcuts in rwg.
---

rwg separates **keys** from **text**, the way the OS does. Keys drive shortcuts and navigation; text arrives through its own channel with IME support. Confusing the two is the classic source of "my input method doesn't work" bugs - this page keeps them straight.

## The key channel

`keydown` / `keyup` fire for physical key presses, with W3C values:

| Field | Content |
|---|---|
| `key` | The logical key: `"a"`, `"Enter"`, `"F5"`, `"ArrowLeft"`. Layout-aware. |
| `code` | The physical key: `"KeyA"`, `"Digit1"`, `"Space"` - layout-independent, for games and shortcuts-by-position. |
| `keyCode` | A numeric code identifying the physical key, based on USB HID usage IDs. Use the `kbd.KeyCode.*` constants for comparisons. |
| `location` | Standard / left / right / numpad. |
| modifiers | Shift / Ctrl / Alt / Meta state. |

Shortcuts are key listeners plus `preventDefault()`. Match by `keyCode` (the physical key) rather than `key`, because `key` follows the current layout and Caps Lock state - a non-Latin layout produces a different letter, and Caps Lock turns `"s"` into `"S"`:

```js
document.on("keydown", (e) => {
  if (e.ctrlKey && e.keyCode === kbd.KeyCode.KeyS) { e.preventDefault(); save(); }
});
```

The engine handles the editing keys itself inside text fields (arrows, Home/End, PageUp/Down, Ctrl+Z/Y, Tab order) - your `keydown` listener still sees them first and can veto.

**Access keys** (Alt mnemonics) work through labels and `accesskey` attributes: Alt+letter activates the control; the `:accesskeys` state lets you reveal the letters while Alt is held ([selectors](/css/selectors/#state-pseudo-classes-rwg)). Screen readers get them through the accessibility tree.

## The text channel

Committed text is a separate stream, not a side effect of keydown:

- **`textinput`** - text was committed: a typed character, an IME result, the emoji panel.
- **`beforeinput`** - *before* an edit, cancelable, with `inputType` (`insertText`, `deleteContentBackward`, `insertFromPaste`, `historyUndo`, ...). This is where a mask or filter rejects input.
- **`input`** - after the edit; **`change`** - on commit (blur/Enter), not per keystroke.
- **`compositionstart` / `compositionupdate` / `compositionend`** - IME composition: the in-progress text is shown inline in the field (with its own underline), and only the result commits.

Listen to `beforeinput`/`input` for "what is in the field", to `keydown` for "what was pressed". Dead keys, CJK input methods, and the OS emoji panel all work because they never pretend to be keys.

## Focus

One focused element per document; Tab moves in `tabindex` order (and scrolls the target into view); `el.focus()` / `el.blur()` from script; `document.activeElement` reads it. The `:focus` / `:focus-visible` / `:focus-within` states drive styling ([selectors](/css/selectors/)). In textareas, the [`tab-key` property](/css/interaction/#interaction) chooses whether Tab indents or moves focus.
