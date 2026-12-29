---
title: Accessibility
description: Accessibility in rwg - the accesskit tree, screen readers, access keys, roles, and what to do in your pages.
---

With the `a11y` feature (on by default), every document publishes an **accessibility tree** through [AccessKit](https://accesskit.dev): UI Automation on Windows, VoiceOver on macOS and AT-SPI on Linux X11. Screen readers read and drive your interface through it. This page is what you get for free and what you still owe your users.

## What the engine provides

- **The tree itself**: elements with their roles (from HTML semantics and `role` attributes), names, states (`:checked`, `disabled`, expanded/collapsed), values, and text - built from the same DOM and styles you write, updated as the document changes.
- **Native controls are already accessible**: buttons announce as buttons, checkboxes report checked/mixed, text fields expose their text by character/word/line, the log view's lines and the textarea's rows have their boxes.
- **Keyboard operability** comes from the focus model: Tab order, focus ring, access keys.
- **Dialogs** expose a dialog role; popup roles follow their root's semantics or explicit role (for example, menu, listbox, or dialog). A modal dialog's world shrinks to the dialog, as it should.

From Rust, the tree is `Document::accessibility_tree(scale)`; custom behaviors contribute through the `describe()` hook ([custom behaviors](/native/controls/)).

## What a screen reader sees

The window is named by the document's `<title>`. Inside it, elements get a role from their tag, or from a `role` attribute:

| Markup | Role |
| --- | --- |
| `<button>`, `<input type="submit">` / `"reset"` / `"button"` | button |
| `<input type="checkbox">`, `<button type="checkbox">` | checkbox, checked, unchecked or mixed |
| `<input type="radio">`, `<button type="radio">` | radio button |
| `<input>`, `<textarea>` | edit field with its value; a password's value is never exposed |
| `<select>` | combo box showing the chosen option |
| `<a href>` | link |
| `<h1>` ... `<h6>` | heading with its level |
| `<img alt="...">` | image; `alt=""` is decorative and left out |
| `<ul>`, `<ol>`, `<li>`, `<table>`, `<tr>`, `<td>`, `<th>` | list, list item, table, row, cell, header |
| `<dialog>`, `<details>`, `<summary>`, `<progress>`, `<meter>`, `<splitter>` | dialog, details, expandable summary, progress, meter, separator |
| `<nav>`, `<main>`, `<header>`, `<footer>`, `<aside>`, `<form>` | landmarks |

Other elements are plain containers: their text is read in place. Text inside `<b>`, `<code>` or `<span>` reads as part of its line.

An element's **name** comes from, in order: `aria-labelledby`, `aria-label`, then what its tag provides (the `<label>` of a field, `alt` of an image, `<legend>` of a fieldset, a submit button's `value`), and finally `title`. Buttons, checkboxes, links and headings are named by their content.

```html
<label for="name">Project name</label>
<input id="name" placeholder="Required">

<button aria-label="Close">x</button>
<div role="button" tabindex="0" aria-labelledby="hint">...</div>
```

States follow the elements: focus, disabled, checked, read-only, required, placeholder, a modal dialog. A screen reader can focus an element, press it (a checkbox toggles, a radio selects) and scroll it into view. It can type into a text field or a `<textarea>` (the page gets `input` and `change`, as for typing), see a `<select>`'s options and pick one, and open its list.

An element with `role="slider"`, `"spinbutton"` or `"progressbar"` reports `aria-valuenow`, `aria-valuemin`, `aria-valuemax` and `aria-valuetext`. When a screen reader steps a slider or spin button, the page receives ArrowUp or ArrowDown, so its own key handler moves the value.

A control drawn by a Rust behavior describes itself through `Behavior::describe`: its role, name, value and state.

An element's **description** is the text of its `aria-describedby` elements, its `aria-description`, or a `title` that isn't already its name. Its `id` is its UI Automation AutomationId, which UI tests can find it by, and its `lang` (inherited) is its culture. A tab or an option reports `aria-selected`, a link `aria-current`, a menu button `aria-haspopup`, and an item `aria-posinset` / `aria-setsize`.

`accesskey="s"` makes Alt+S focus or activate the element: the Latin letter on the physical key matches on any layout, several elements with one key take focus in turn, and `body:accesskeys` holds while Alt is down so a stylesheet can underline the letters. An element's **access key** and its **shortcut** (`aria-keyshortcuts`) reach a screen reader as UI Automation's AccessKey and AcceleratorKey. On Windows an access key without Alt gets it, the way it's pressed there: `accesskey="s"` reads "Alt+S". The shortcut is passed as the page writes it: write it the way the platforms the application is for expect, such as `aria-keyshortcuts="Control+S"`.

Content that changes on its own is announced when it's a **live region**: `aria-live="polite"` or `"assertive"`, `role="status"`, `"log"` or `"alert"`, or an `<output>`. Its text is read when it changes; with `aria-atomic="true"` the whole region is.

## What you owe

The engine can't invent meaning. Four habits cover most of it:

1. **Label every control.** A `<label for>` or a wrapping `<label>` is announced with the field; an icon-only button needs an accessible name (`aria-label` or visually hidden text).
2. **Use real elements.** `<button>` is focusable, activatable, and announced as a button; a `<div onclick>` is none of those. Unknown/custom tags are generic containers - give component hosts a `role` when they act like a control.
3. **Keep it keyboard-drivable.** Everything clickable should be reachable by Tab and activatable by Enter/Space. Access keys (`accesskey="s"` -> Alt+S, plus `aria-keyshortcuts` for advertised shortcuts) are first-class: they reach UI Automation as `AccessKey`/`AcceleratorKey` ([keyboard and IME](/concepts/keyboard-and-ime/)).
4. **Don't hide meaning in color alone.** State that only a color carries is invisible to a screen reader and to many users; pair it with text or an attribute (`:state(...)`, `aria-*`).

## Focus and announcements

- The focus ring is the `:focus-visible` outline from the UA sheet - restyle it, don't remove it.
- Value and state changes (a checkbox toggled, a progress bar advancing, a select's choice) are announced through the tree's update events; you don't fire anything yourself.
- Live regions are supported: `aria-live="polite"` or `"assertive"` selects announcement priority, and `"off"` disables it. Roles such as `status` and `log` imply polite announcements; `alert` implies assertive announcements. Update the region's text and the accessibility tree carries the change. Check actual announcements with the target screen reader.

## Verifying

On Linux X11, check that the accessibility bus is available in your desktop session. Start Orca on Linux, Narrator on Windows (Win+Ctrl+Enter) or VoiceOver on macOS (Cmd+F5) and walk your app with the keyboard only. The tree answers what you built; the gaps are almost always missing names and div-buttons.
