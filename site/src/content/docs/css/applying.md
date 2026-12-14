---
title: How styles apply
description: Where rwg gets CSS, the cascade order, CSS-wide keywords, inheritance, and style diagnostics.
---

The pipeline for every stylesheet:

```
CSS -> tokenizer -> parser (nesting expanded here) -> selector matching
    -> cascade -> ComputedStyle -> layout -> paint
```

This page covers the sources, the cascade, and what happens to invalid input.

## Sources

In the order they join the cascade (later wins at equal specificity):

1. **The UA stylesheet** - built in, per platform ([UA styles](/css/compatibility/)). Replace it per document with `Document::set_user_agent_css`.
2. **Application sheets** - `rwg::add_css(src)` on the host, prepended before every page's own styles.
3. **The page's styles** - `<style>` blocks, external `<link rel=stylesheet>`, and CSS `@import`s, in document order. [External `<link>` stylesheets and CSS `@import`](/guides/external-assets/#stylesheets-and-css-urls) load through the resource pipeline, so relative URLs need the document's base URL set.
4. **Rust-side author CSS** - `Document::add_author_css(src)` (and `add_author_css_from(other)` to share).
5. **Inline `style="..."` attributes** (the `Inline` origin).

## The cascade

Origins by increasing strength: **UserAgent < User < Author < Inline**. `!important` declarations beat all normal ones, in reversed origin order (Author important < User important < UserAgent important); an `!important` in a `style=""` attribute is strongest of all. Within one level, **specificity** decides, then **source order**. There are no cascade layers (`@layer` is not supported).

## CSS-wide keywords

`inherit`, `initial`, and `unset` work in every property, including shorthands (they expand to the longhands) and `all` (`all: unset` resets a component). `unset` means `inherit` for inherited properties and `initial` for the rest. `revert` currently behaves as `unset` - there is no per-origin cascade to roll back to.

## Inheritance

Inherited properties:

- `color`, `direction`;
- `font-family`, `font-size`, `font-weight`, `font-style`;
- `line-height`, `text-align`, `white-space`, `letter-spacing`, `text-indent`, `text-transform`, `overflow-wrap`, `word-break`, `tab-size`;
- `visibility`, `pointer-events`, `cursor`, `caret-color`, `caret-shape`, `caret-animation`, `caret-blink-time`, `caret-foreground`;
- `scrollbar-color`, `scrollbar-width`, `scrollbar-reveal`;
- `interpolate-size`, `interactivity`, `tab-key`;
- `list-style-type`, `list-style-position`;
- custom properties (`--x`).

Everything else does not inherit.

## Performance notes

Identical computed styles are stored once (interned, and shared between identical siblings), and rarely-set properties live in separate shared blocks - a thousand rows with one class do not cost a thousand style copies. Restyle is staged: only subtrees whose selectors could match differently are recomputed ([the frame](/concepts/the-frame/)).

## Diagnostics

CSS problems go to the document's diagnostics sink (`rwg::set_diagnostics`, stderr by default):

- `css.parser` - an unparsable selector (the rule is dropped) or an unsupported nested at-rule;
- `css.cascade` - `var()` with no value and no fallback (the declaration is dropped);
- `css.functions` - an error from a [native CSS function](/css/values/#native-css-functions);
- `engine.chrome` - a background on system title-bar content.

**Silent:** an invalid value for a known property (dropped without a message), an unknown property (stored verbatim, no effect), line/column numbers in messages.
