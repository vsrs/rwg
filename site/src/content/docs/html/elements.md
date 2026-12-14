---
title: Elements
description: The HTML elements rwg supports, their default styling, and how unknown and custom tags behave.
---

rwg parses **permissive HTML**: the familiar tags work as expected, malformed markup is repaired with implied end tags, and unknown tags are kept as ordinary elements. This page is the element index; forms get their own page: [forms and controls](/html/forms/).

## `<html>` and `<body>` are optional

A document can be a fragment: write just the content, and the parser wraps it into `<html>` and `<body>` itself, the way browsers do - `<style>` and `<script>` blocks work at the top level too. Write the full skeleton when you need attributes on `<html>` (a `color-scheme`, or `width`/`height` for a [page-sized window](/html/window-chrome/#page-sized-windows)) or on `<body>`.

## rwg tag shorthands

rwg supports concise tag syntax in HTML and JSX. For opening tags:

| Shorthand | Equivalent attributes |
| --- | --- |
| `<button.primary>` | `<button class="primary">` |
| `<div#main.card>` | `<div id="main" class="card">` |
| `<input\|text>` | `<input type="text">` |

In HTML, shorthand tokens can also be separated by spaces:
`<div #main .card>`. Duplicate attributes keep the first value, including
when one spelling is a shorthand. Shorthand classes are combined with
explicit classes.

[JSX](/script/jsx/) supports the same suffixes, with explicit props taking
precedence over shorthand props and classes combined. It also allows
omitting the `div` name: `<.card/>` means `<div class="card"/>`.
Standard-looking markup is generally easier to share with HTML-aware tools.

## How elements get their look

Every element's default comes from the built-in **UA stylesheet** ([UA styles and compatibility](/css/compatibility/)): structural `display`, text defaults (`system-ui`; Windows: 16px, `line-height: 1.4`; macOS: 13px, `line-height: 1.23`), and control bindings. Everything in it can be overridden with ordinary CSS.

- **Block by default:** `div`, `section`, `article`, `aside`, `nav`, `header`, `footer`, `main`, `h1`-`h6`, `p`, `blockquote`, `pre`, `figure`, `address`, `hr`, `details`, `summary`, `hgroup`, `menu`, `caption`, `center`, `search`, and the form elements below.
- **Hidden:** `head`, `style`, `script`, `meta`, `link`, `title`, `col`, `colgroup`, `noscript`, and `dialog` without `open`. The `hidden` attribute and `input[type=hidden]` are `display: none`.
- **Unknown tags** (including your own, like `<user-card>`) parse as ordinary elements, inline by default. Give them a `display` in CSS; they can host [script components](/concepts/scripting/#components) and [behaviors](/concepts/events-and-behaviors/).

## Text-level elements

| Elements | Default |
|---|---|
| `b`, `strong` | bold |
| `i`, `em`, `cite`, `dfn`, `var`, `address` | italic |
| `small` | 0.83em |
| `u`, `ins` | underline |
| `s`, `strike`, `del` | line-through |
| `abbr` | dotted underline |
| `sub` / `sup` | sub/super, smaller |
| `mark` | yellow background |
| `q` | quotes via `::before`/`::after` (`open-quote`/`close-quote`, language-aware) |
| `nobr` | `white-space: nowrap` |
| `br`, `wbr` | line break; wrap opportunity |
| `bdi`, `bdo`, `dir` | bidi isolation/override ([text and fonts](/css/text/#direction-and-bidi)) |
| `span` | no default styling |

## Lists

`ul`, `ol`, `menu` are blocks with list styling; `li` is `display: list-item`. Markers (`disc`, `circle`, `square`, `decimal`, roman/alpha variants, `disclosure-open/closed`) are styled with [`list-style`](/css/layout-properties/#lists); `<ol start>`, `reversed`, and `<li value>` set numbering. `dl`/`dt`/`dd` are blocks with the usual indents.

## Tables

Enable the `table` Cargo feature for shared column tracks across rows of an HTML `<table>`. Without it the table elements fall back to block layout. The feature enables `grid` and works without scripting. Run `cargo run -p rwg-example-table` for the native table and virtual data source example.

## Trees

The `tree` feature supports nested lists as native trees. The `vtree` feature adds asynchronous loading of children and enables `tree`. Run `cargo run -p rwg-example-tree` to explore selection, expansion and keyboard navigation.

## Embedded and replaced content

- **`img`** - a replaced element: intrinsic size from the decoded image, aspect ratio preserved when one dimension is set. `src` loads through the resource pipeline ([images guide](/concepts/layout/#replaced-elements-and-images)).
- **`hr`** - a block rule.
- **`iframe`, `video`, `audio`, `canvas`, `svg`, `object`** - not implemented; they parse as unknown elements.

## Interactive elements

| Element | Page |
|---|---|
| `a[href]` | [forms and controls](/html/forms/#links) |
| `button`, `input`, `select`, `textarea`, `label`, `form`, `fieldset`, `progress`, `meter` | [forms and controls](/html/forms/) |
| `details` / `summary` | a disclosure widget out of the box: click toggles `open`; the summary shows a disclosure triangle |
| `dialog` | [dialogs](/html/dialogs/) |
| `frameset`, `splitter` | [frameset and splitter](/html/frameset/) |
| `popup` | a [popup](/html/popups/) surface element, hidden until shown (`:popup`); used by tooltips and menus |

## Window-level elements

- **`<title>`** - the window's title; with markup inside it becomes a custom title bar: [window title and chrome](/html/window-chrome/).
- **`<html>` sizing** - `width`/`height` on `<html>` can size the window to the page: [page-sized windows](/html/window-chrome/#page-sized-windows).

## Entities

Character references (`&amp;`, `&#x2193;`, 171 named entities) are covered in [entities](/html/entities/).
