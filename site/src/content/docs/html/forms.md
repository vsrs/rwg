---
title: Forms and controls
description: Input elements in rwg - what each input type becomes, the built-in controls, and form values.
---

Every control in rwg is an ordinary element plus a native [behavior](/concepts/events-and-behaviors/), bound by the UA stylesheet through the [`behavior:` property](/css/interaction/#the-behavior-property). This page lists the controls and what each one does; the styling hooks for each are in the behavior's own section.

## What each `input` type becomes

| `type` | Behavior | Notes |
|---|---|---|
| (missing), `text`, `search`, `password`, `email`, `url`, `tel` | `edit` | single-line text editing |
| `checkbox`, `radio` | `checkbox`, `radio` | checkable, `:checked` state |
| `submit`, `button`, `reset` | `button` | a push button with the `value` as its label |
| `hidden` | - | `display: none` |
| `number`, `range` | - | recognized in [form values](#form); a dedicated editor is not built yet |
| `color`, `date`, `month`, `week`, `time`, `datetime-local`, `file`, `image` | - | parsed as plain elements; no picker UI yet |

## Text fields

`input` (text kinds) and `textarea` are real editors: caret and selection by mouse and keyboard, clipboard (copy/cut/paste), undo/redo, IME input, `placeholder`, `readonly`, `disabled`. Script sees `value`, `selectionStart` / `selectionEnd`, `setSelectionRange`, `select()`.

- **Single-line** (`edit`): horizontal scrolling, `text-align`, overwrite mode via Insert (`:overwrite` state).
- **Multi-line** (`textarea`): soft wrap (`wrap="off"` for none), virtualized lines, `maxlength`, and a rich styling surface - line numbers (`gutter`), syntax highlighting (`line.<class>`, `run.<class>`), inline widgets (`inline.<class>`). See [Multiline text editor](/guides/text-editor/) and [virtual parts](/native/virtual-parts/).

Both forms share [caret and selection styling](/guides/carets-and-selections/).

## Checkable controls

`input[type=checkbox]` / `[type=radio]` draw their box natively and are styled as ordinary blocks; the mark's color follows the element's `color`. The same behaviors attach to **container** buttons - `<button type=checkbox>` / `<button type=radio>` - which hold arbitrary label content, with the box as a virtual `indicator` part:

```css
button[type=checkbox] indicator { color: #0a58ca; }
:root { --rwg-check-size: 16px; --rwg-check-gap: 10px; }
```

`--rwg-check-size` (13px in the Windows theme, 14px in the macOS theme) sizes the box in both forms; `--rwg-check-gap` (default 6px) sets the indicator-to-caption distance for the button form.

## Buttons

`<button>` and `input[type=submit|button|reset]` are push buttons (the input kinds take their label from `value`, with "Submit"/"Reset" defaults). A button's label is centered vertically even with a fixed height (`align-content: center` in the UA sheet). Variants:

- `<button type=checkbox|radio>` - checkable containers (above).
- `<button type=split>` - a [split button](#split-button): an action area plus a dropdown arrow.

Inside a `<dialog>` or `<form>`, buttons gain default/cancel semantics: [dialogs](/html/dialogs/#the-dialog-is-a-form).

## Select

`<select>` is a stylable block showing the chosen label and an arrow; the dropdown list opens as a separate [popup window](/html/popups/) (styled by the same CSS, keyboard navigable, scrolls when long). `<optgroup>` renders as a non-selectable group heading; `<option>` labels are plain text.

## Label and access keys

`<label>` forwards activation to its control (click the caption, focus the field) and shares `:hover`/`:active` with it. Label the control with `for=` or by nesting. Access keys (Alt mnemonics) work through the label's underlined letter; the `:accesskeys` state lets you reveal them while Alt is held.

## Form

`<form>` is an interaction scope rather than a submission mechanism: **Enter** activates its default button and **Esc** its cancel button (staying inside the form), and `form.value` collects the fields as one object. There is no form submission or `action` - buttons do what their handlers do. Fields with a `name` attribute are the form's data:

| Field | Value |
|---|---|
| text kinds, `select`, `textarea` | string |
| `number`, `range` | number, or `null` when empty |
| checkbox | `true` / `false`; with a `value` attribute, that string when checked |
| radio group | the checked `value`, or `null` |
| named element containing named fields | nested object |

Buttons, unnamed fields, and fields inside a nested form/dialog are excluded.

## Fieldset and legend

`<fieldset>` groups controls; `<fieldset disabled>` disables every contained control except those in its first `<legend>`. The legend sits in the top border.

## Progress and meter

`<progress>` and `<meter>` are gauges: the element is the track, its virtual `bar` part is the value, both themed by the UA sheet and stylable in CSS. `<progress>` without `value` is indeterminate (an animated bar is opt-in).

## Links

`a[href]` gets the `hyperlink` behavior: keyboard focus, activation on Enter, and a `navigate` request the host decides on (there is no browsing - an app opens links itself, e.g. in the system browser).

## Split button

`<button type=split>` is an action button with an attached dropdown: the main area fires the action, the arrow opens a menu (a `menu[popup]` element). The menu supports current-item tracking and keyboard navigation. The full popup model - menu items, the `command` event, editable HTML popups - is in [popups, menus, and tooltips](/html/popups/).
