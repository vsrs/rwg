---
title: Text and fonts
description: Font and text properties, decoration, wrapping and breaking, tabs, direction and bidi, and logical properties.
---

Text is shaped and rendered by the selected backend (DirectWrite on Windows, CoreText on macOS). Headless `CrudeText` measurements are useful for behavior checks but do not predict exact native glyph widths, fallback fonts or emoji appearance.

## Fonts and text

| Property | Values and notes |
|---|---|
| `font-family` | a list of families |
| `font-size` | lengths, `%`, `xx-small` ... `xx-large`, `smaller` (= 0.83em), `larger` (= 1.2em) |
| `font-weight` | 1-1000, `normal`, `bold`, `lighter` (= 300), `bolder` (= 600) - without regard to the parent |
| `font-style` | `normal`, `italic`, `oblique` |
| `line-height` | `normal`, a number, a length |
| `text-align` | `start`, `end`, `left`, `right`, `center`; `justify` works as `start` |
| `white-space` | `normal`, `nowrap`, `pre`, `pre-wrap`, `pre-line` |
| `letter-spacing` | `normal`, a length |
| `text-indent` | a length (`hanging` / `each-line` ignored) |
| `vertical-align` | `baseline`, `sub`, `super`, `text-top`, `text-bottom`, `middle` (by the font's real x-height), `top`, `bottom`, a length, `%` |

The UA stylesheet sets `system-ui` on `html`. Body text and form controls inherit it, so no `body { font-family: system-ui; }` rule is needed. Override it when choosing a different face:

```css
body { font-size: 16px; line-height: 1.5; }
h1 { font: 700 24px/1.2 system-ui; }
.caption { font-size: 13px; color: #596775; }
.code { font-family: ui-monospace, Consolas, monospace; }
```

Use an ordered `font-family` list with a generic fallback*. Fonts must be available to the backend; `@font-face` does not load webfonts, and a font name in CSS is not a bundled asset. Test missing glyphs, fallback and emoji on the deployment machine.

**The `font` shorthand:** `[style || weight || variant || stretch]? size [/ line-height]? family`, e.g. `font: italic bold 14px/1.4 "Segoe UI", sans-serif`. Omitted style/weight/line-height reset to `normal`, as shorthands do. `font-variant` / `font-stretch` keywords are accepted and ignored. System font keywords (`menu`, `caption`, ...) give `system-ui` 12px - the Windows message font.

**`text-transform`:** `none`, `uppercase`, `lowercase`, `capitalize`; inherited, applied to text before layout (not in input fields). `capitalize` starts a word at the beginning of every text node too.

For ordinary text, `text-transform` changes only its presentation, not `textContent`. It is not applied to an `<input>` or `<textarea>` value. Normalize saved data separately when necessary. Casing is Unicode-based but not locale-specific; Turkish dotted `i`, for example, has no language-aware special case.

## Whitespace

```css
.paragraph { white-space: normal; }
.single-line { white-space: nowrap; }
.log { white-space: pre; overflow: auto; }
.preview { white-space: pre-wrap; }
```

`normal` collapses source whitespace and wraps text. `nowrap` suppresses wrapping; it does not create an ellipsis. `pre` preserves spaces and line breaks without ordinary wrapping. `pre-wrap` preserves them while allowing wrapping. Put long text in a constrained box if overflow should scroll.

For untrusted or user-authored text, assign `textContent`, not `innerHTML`. Entity syntax is parsed from HTML source, not from a later text assignment. For editable multiline text use `<textarea>` ([Multiline text editor](/guides/text-editor/)).

## Decoration

`text-decoration` and `-line` / `-style` / `-color` / `-thickness`, `text-underline-offset`: `underline` / `overline` / `line-through` in any combination; styles `solid`, `double`, `dotted`, `dashed`, `wavy` - drawn as geometry by the native rendering backend. Position and thickness are `em`-based approximations, not font metrics.

rwg extensions for fine tuning: `text-underline-relative-offset`, `text-decoration-wavy-amplitude`, `text-decoration-wavy-wavelength`.

```css
.link {
  text-decoration-line: underline;
  text-decoration-style: dotted;
  text-decoration-color: #2563eb;
  text-decoration-thickness: 1px;
  text-underline-offset: 3px;
}
.removed { text-decoration: line-through; }
```

Prefer a visible label as well as decoration or color for important state. The repository's `cargo run -p rwg-example-decorations` gallery demonstrates text decoration on the native renderer.

**No:** `text-shadow`, `text-overflow`, `hyphens`.

## Long words and tabs

Both properties inherit:

- **`overflow-wrap`** (old name `word-wrap`): `normal`, `break-word`, `anywhere`. A word that fits no line first wraps to a fresh line; if it still doesn't fit, it is cut at cluster boundaries. `anywhere` also shrinks min-content to the widest cluster; `break-word` doesn't.
- **`word-break`:** `normal`, `break-all` (a line fills to the end, the word cut where it ends), `keep-all` (as `normal`), `break-word` (as `normal` with `overflow-wrap: anywhere`).

```css
/* Cut only when needed; may shrink to one cluster. */
.path { overflow-wrap: anywhere; }
/* Fill every line to its end. */
.hash { word-break: break-all; }
```

Without one of these rules, a long path, URL or hash can force an intrinsic minimum wider than its parent. In a flex or grid layout, also put `min-width: 0` on an item that must shrink.

Long words are not cut under `white-space: nowrap` and `pre`. The textarea's UA style is `overflow-wrap: break-word`, as in browsers. CJK in-word breaking is not implemented yet.

**`tab-size`:** a number (how many spaces, default 8) or a length; inherited. Under `white-space: pre` / `pre-wrap` a tab advances to the next tab stop, counted from the line start; a stop closer than half a space is skipped. With collapsing whitespace a tab is a plain space.

## Direction and bidi

On by default (the `rtl` and `bidi` features):

- **`direction: ltr | rtl`** (inherited), **`unicode-bidi`** (`normal`, `isolate`, `bidi-override`, `isolate-override`, `plaintext`, `embed`). The `dir="rtl|ltr"` attribute sets direction and isolates; `<bdi>` isolates, `<bdo>` overrides.
- **An RTL box is mirrored:** flex, grid, and blocks run right to left, `text-align: start` goes right, list markers and indents move right, the scrollbar moves left, x-scrolling runs from 0 to minus the range, as `scrollLeft` in browsers.
- **Bidi in a line:** UAX #9 levels (from DirectWrite on Windows), isolations included; Hebrew and Arabic read correctly, mixed with Latin and numbers; `<bdi>` and `dir=auto` resolve by the first strong letter; list numbers in RTL are `.1`.
- **Fields:** `<input>` and `<textarea>` edit RTL and mixed text - caret, click, and selection follow the visual text; in an RTL field the arrows swap; an RTL textarea's line numbers sit on the right.

## Logical properties

Work regardless of `rtl` (resolving as LTR without it): `margin-`, `padding-`, `inset-`, `border-` x `inline` / `block` x `-start` / `-end`, the two-sided forms (`margin-inline: 4px 8px`), and `border-inline-start-width` / `-style` / `-color` and friends. The side comes from the element's own computed `direction`. `inherit` / `initial` on a logical name is not supported.

**No:** `writing-mode`.

## Test real content

Inline blocks, images and form controls inside a line are laid out as single boxes and aligned by `vertical-align`. For icon-and-text controls, a flex row is usually more predictable.

Text-field caret movement is grapheme-aware, but JavaScript strings use UTF-16 offsets and native Rust APIs use UTF-8 byte offsets where documented. Do not equate bytes, UTF-16 units and visible characters.

Test long filenames, accented text, emoji, large font sizes and narrow windows on the real host. See [Forms and controls](/html/forms/), [Right-to-left text and layout](/guides/rtl/) and [Accessibility](/guides/accessibility/).

## Related guides

- [Carets and selections](/guides/carets-and-selections/) covers text-field caret and selection styling.
- [Multiline text editor](/guides/text-editor/) covers `<textarea>` usage, highlighting, marks, and line numbers.

\* On macOS, rwg tries the family list in order and uses the first installed face. On Windows, rwg currently chooses the first CSS family; later names do not provide family fallback, though DirectWrite still supplies fallback glyphs for characters missing from that face.
