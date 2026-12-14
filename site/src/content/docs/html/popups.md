---
title: Popups, menus, and tooltips
description: The popup window model - dropdown menus, split buttons, editable HTML popups, and hover tooltips styled by the page's CSS.
---

Desktop UI lives partly outside the page's rectangle: dropdowns, menus, and hover tips. In rwg these are **popup windows** - owned, non-activating windows rendered by the same engine, styled by the same CSS, driven by the same events. This page covers the popup model, menus and split buttons, and tooltips.

## The popup model

An element carrying the **`popup` marker attribute** is a popup surface: hidden in the page (`[popup] { display: none }` in the UA sheet), shown in an owned window when activated. While open, the root matches the **`:popup`** state and the owner matches **`:owns-popup`**.

- **DOM identity survives.** The root keeps its authored place in the document - node ids, parents, listeners, components, and edited values all persist across closing and reopening. It must be connected, outside its owner, and must not contain the owner.
- **`closePopup()`** on the root closes it (returns whether it was open; repeated closes return false).
- **Lifecycle events** on the popup root, all bubbling:

| Event | Meaning | Cancelable |
|---|---|---|
| `beforepopup` | Before measurement and native creation; synchronous DOM changes are included in sizing. | Yes |
| `popupopened` | The host created the window and prepared size and layout (not a promise of finished images). | No |
| `popupclosed` | The native popup instance has closed. | No |

Failed creation emits no opened/closed pair; a delayed close notification for an old instance is suppressed once the same root has reopened.

## Menus

A `<menu popup>` holds command items: immediate `<li>` children, or any element with `role="menuitem"`. Text and icons inside an item activate the nearest item; an unmarked interactive child (an input, its own button) keeps its own action.

```html
<button id="save" type="split" menu="save-menu">Save</button>
<menu id="save-menu" popup aria-label="Save options">
  <li>Choose an action</li>
  <li value="save-as"><span>Save as...</span></li>
  <li value="save-copy">Save a copy</li>
  <li value="export" disabled>Export</li>
</menu>
<script>
  document.querySelector("#save").on("command", (e) => runCommand(e.detail.value));
</script>
```

- **Items without a `value` are automatically `disabled`** (an explicit author `disabled` survives; `value=""` is a valid value; an explicit `role="menuitem"` needs no `value` - its command value defaults to `""`). Style non-form menu items with `[disabled]`.
- **Activation:** the item's ordinary `click` follows the full DOM propagation path, then the engine closes the popup and sends **`command`** to the owner with `detail.value`. A delegated click handler can take over instead:

```js
document.on("click", "#save-menu > li[value=save-as]", function (event) {
  event.preventDefault();      // suppresses the fallback command; the menu still closes
  showSaveAsDialog();
});
```

Merely installing a listener, `stopPropagation()`, or calling `closePopup()` does **not** suppress the command - only `preventDefault()` does.

## Editable HTML popups

The popup root may be an ordinary panel with text controls and arbitrary HTML - a quick settings sheet, a filter editor:

```html
<button type="split" menu="settings">Settings</button>
<menu id="settings" popup role="dialog" aria-label="Document settings">
  <label for="name">Name</label>
  <input id="name" autofocus>
  <textarea id="notes"></textarea>
  <button type="button" role="menuitem" value="apply">Apply</button>
  <button id="close-settings" type="button">Close</button>
</menu>
<script>
  document.on("click", "#close-settings", function () {
    this.closest(":popup")?.closePopup();
  });
</script>
```

## Split button

`<button type="split" menu="...">` has two independent regions: the main area emits a normal `click`; the arrow opens the element whose id is in `menu`. The button is an action button - it does not implicitly submit a form. Rich caption children work as with other buttons. (`input[type=split]` and a toggle split button are not supplied.)

While a split button's popup is open, the owner matches `:owns-popup`. Only one split-button popup is active in a document at a time. The `<select>` dropdown uses the same popup lifecycle and states, with events targeting the select itself: [forms and controls](/html/forms/#select).

## Tooltips

A tooltip comes from one of four sources:

| Source | Content |
|---|---|
| `title="..."` | plain text |
| `tooltip="..."` | HTML markup |
| `tooltipid="id"` | an element of the page, usually a hidden `<popup>` |
| a `tooltiprequest` listener | built when the tip shows: HTML or an element |

**Plain text.** A newline in `title` starts another line (`&#10;` in markup, `\n` from script). The attribute is unrelated to the `<title>` element.

**Rich tooltips.** `tooltip` takes HTML, escaped inside the attribute value:

```html
<button tooltip="&lt;b&gt;Counts&lt;/b&gt; your clicks - a &lt;i&gt;rich&lt;/i&gt; tooltip">
  Click me
</button>
```

For more than a line, keep the content in the page and point at it:

```html
<a href="https://example.com/" tooltipid="site-tip">example.com</a>
<popup id="site-tip">
  <b>example.com</b>
  <ul><li>a navigate event fires</li><li>this page cancels it</li></ul>
</popup>
```

A `<popup>` is never drawn in the page itself; in the tooltip it is the root, with `role="tooltip"` set.

**Styling from the page.** A showing tip is an element of the page's document (a `<rwg-tip>` at the end of `<body>`) displayed by the host in a window of its own - so the page's style sheets reach it:

```css
popup[role="tooltip"] { border-radius: 4px; background-color: var(--panel); }
popup[role="tooltip"] ul { margin: 4px 0 0; padding-left: 16px; }
```

The built-in look (Windows 11 colors, padding, a 400px maximum width) is in the UA sheet, so any page rule for `[role="tooltip"]` wins. A plain `title` tip is a `<popup role="tooltip" class="rwg-text">`, styled by the same rules. Because the tip sits in `<body>`, rules keyed to the owner (`.toolbar > popup`) don't reach it; the content is a copy, so script listeners on the original `tooltipid` element don't run in it.

**Built on demand: `tooltiprequest`.** An element listening for `tooltiprequest` is asked for its tip each time it shows:

```js
counter.addEventListener("tooltiprequest", (e) => {
  e.tooltip = clicks ? `<b>${clicks}</b> clicks so far` : "<i>no clicks yet</i>";
});
```

`e.tooltip = "<html>"` shows markup; `e.tooltip = element` shows that element, as `tooltipid` does; `e.preventDefault()` shows no tip; setting nothing falls back to `title` / `tooltip` / `tooltipid`, then the ancestors'. The event doesn't bubble. In a component the declarative form works: `["on tooltiprequest"](e) { ... }`.

**Inheritance and suppression.** The engine walks from the hovered element through its ancestors, checking at each: native behaviors, a `tooltiprequest` listener, `title`, `tooltip`, `tooltipid` - first result wins. An explicitly empty `title` or `tooltip` stops the walk rather than falling back.

**Display behavior** (the supplied hosts): the tip shows after the OS double-click time and hides automatically after ten times that; clicking, keyboard input, wheel activity, or caption interaction dismisses it until the hover identity changes; leaving or deactivating the window clears it; moving within the same element doesn't restart the delay. It opens near the pointer, adjusted into the monitor's work area, in a separate non-activating window that takes no focus and intercepts no input - nothing inside a tooltip is clickable. Its colors follow the page's scheme, and its images and fonts load as the page's do.

A native behavior can also supply different tips for painted regions inside one control (`Behavior::tooltip_at`) - useful for controls that paint many regions that aren't DOM children.

**Keep essential information visible.** Tooltips are hover assistance, not a replacement for a visible label, a validation message, or keyboard help - automatic keyboard-focus tips and an accessibility description bridge are not provided. If an action needs explanation to be usable, show it in the document.
