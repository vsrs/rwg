---
title: Selectors
description: The selector engine - combinators, attribute selectors, pseudo-classes, named states, pseudo-elements, and virtual parts of native controls.
---

## Basics and attributes

- **Simple:** `*`, type (`button`, `my-widget`), `#id`, `.class`, compounds (`button.primary#save`), comma lists. A numeric id needs an escape (`#\\31 23`) or `[id="123"]`.
- **Attributes:** `[a]`, `[a=v]`, `[a="v"]`, `~=`, `|=`, `^=`, `$=`, `*=`, and the case-insensitive flag (`[a=v i]`).
- **Combinators:** descendant (space), `>`, `+`, `~`.

## Pseudo-classes

| Pseudo-class | Behavior |
|---|---|
| `:hover`, `:active` | set by the engine from the pointer |
| `:focus`, `:focus-within` | set from the focus model |
| `:focus-visible` | keyboard focus only, **including text fields** (browsers also give it to clicked text fields; rwg does not) |
| `:checked` | set by `checkbox` / `radio` behaviors; initial state from the `checked` attribute |
| `:indeterminate` | from the `indeterminate` attribute or `Document::set_indeterminate` (rwg extension - HTML has no such attribute) |
| `:disabled` / `:enabled` | `:disabled` - a form element (`button`, `input`, `select`, `textarea`, `option`, `optgroup`, `fieldset`) with the `disabled` attribute, or any element in the `disabled` state; `:enabled` - a form element without it. `<fieldset disabled>` disables nested form elements except those in its first `<legend>`. A composite control's host with a disabled scope counts too |
| `:read-write` / `:read-only` | `:read-write` - a text field (`input` text kinds, `textarea`) without `readonly`, not `:disabled`; `:read-only` - everything else |
| `:root`, `:empty` | structural |
| `:dir(rtl)`, `:dir(ltr)` | from the nearest `dir` attribute up the tree, else `ltr` |
| `:first-child`, `:last-child`, `:only-child` | structural |
| `:first-of-type`, `:last-of-type`, `:only-of-type` | structural |
| `:nth-child()`, `:nth-last-child()`, `:nth-of-type()`, `:nth-last-of-type()` | `An+B`, `odd`, `even`; no `of S` |
| `:not()`, `:is()` (alias `:matches()`), `:where()` | the argument is a list of **compound** selectors, no combinators: `:is(.a .b)` does not parse and the rule is dropped with a diagnostic. `:where()` has zero specificity |

**No:** `:has()`; `:placeholder-shown`, `:invalid` and the other form pseudo-classes beyond those listed; `:lang()`. An unknown pseudo-class breaks nothing - the rule simply doesn't match.

### State pseudo-classes (rwg)

- `:kbd-hover` highlights the current option or menu item during keyboard navigation.
- `:primary-hover` and `:primary-active` style the action region of a [split button](/guides/split-button/).
- `:window-inactive` - on `<body>` while the window is inactive.
- `:overwrite` - on a text field in overwrite mode (Insert toggles it per field; `el.overwrite` from script, `Document::set_overwrite` from Rust). Style the replacement caret with it: `textarea:overwrite { caret-shape: underscore }`.
- `:dark` - on `<html>` when the page's used scheme is dark. `color-scheme: dark` chooses it regardless of the preference; `color-scheme: light dark` chooses it when the dark preference is set. Only with `light dark` does `:root:dark .x {...}` follow the same preference as `@media (prefers-color-scheme: dark) { .x {...} }`; without a dark opt-in, `:dark` never turns on.
- `:accesskeys` - on `<body>` while Alt is held, so you can underline access-key letters: `:accesskeys label u { text-decoration: underline }`. Set only when some rule tests it.

### Named states

Any unfamiliar `:name` parses as an element **state** with that name, matching when the host or a behavior sets it via `Document::set_state(node, "name", true)`. This is how controls expose their internals to CSS.

- Names the engine knows but never sets itself: `:expanded`, `:collapsed`, `:current`, `:default`, `:target`, `:link`, `:visited` - ready-made vocabulary for your app.
- `:state(x)` is the same state as `:x`, spelled the Custom State Pseudo-class way.

## Pseudo-elements

- **`::before` / `::after`** create a box from `content`: strings, `attr(name)`, and `open-quote` / `close-quote` (language- and nesting-aware, from the nearest `lang` and `<q>` depth; `no-open-quote` / `no-close-quote` produce nothing), in any combination. Style comes from its own rules, inherited from the element; any `display` (default `inline`), `position: absolute` works. `content: none` / `normal`, a missing `content`, or an unrecognized value (`counter()`, `url()`) - no box. Selectors, `textContent`, markup, and script don't see these boxes; hit-testing goes to the element. `img`, `input`, `textarea`, `select`, `br` have none. **No:** transitions/animations of their style, `::before:hover`.
- **`::selection { background-color }`** - the selection color in `<input>`, `<textarea>`, and `log-view`. Defaults come from the UA sheet; `color` inside `::selection` is not used.
- `::marker`, `::placeholder`, `::first-line`, `::first-letter` parse but their rules are **ignored**.
- An input's placeholder text is painted in `color` at 55% opacity.

## Virtual parts

[Virtual parts](/native/virtual-parts/) are regions of native controls that aren't present in the DOM but can be styled as if they were descendant tags. The idea resembles Shadow DOM's `::part()`, but uses an ordinary descendant selector:

| Part | Where |
|---|---|
| `indicator` | `button[type=checkbox\|radio] indicator` - the box or circle; its `color` is the mark's color |
| `line.<class>` | `textarea line.h1 { font-size: 1.5em; background-color: ... }` - a highlighted line (from a Rust or JS highlighter); margins, background across the full width, and a left border also work |
| `run.<classes>` | `textarea run.keyword { color: ... }` - a highlighted span; all the highlighter's classes apply at once (`run.keyword.error`); a run inside a marked line inherits from its `line`; any text property works |
| `gutter` | `textarea gutter { display: block; ... }` - line numbers (off by default); width follows the digit count, `margin-inline-end` is the gap to the text |
| `inline.<class>` | `textarea inline.hint { color: #888 }` - an inline widget placed by a highlighter or host marks, with its own size, text, padding, border, background |
| `gutter`, `run.<class>` | `log-view gutter`, `log-view run.error` - the log view's line numbers and highlighted runs; its selection is `log-view::selection` |
