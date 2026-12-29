---
title: SplitButton menus and editable popups
description: Independent primary and dropdown actions, command events, popup lifecycle, keyboard navigation, and editable HTML content.
---

`<button type="split">` has two independent regions. The main area emits a
normal `click`; the arrow opens the connected element whose ID is in `menu`.
The supplied Windows, macOS and Linux X11 hosts show that element in an owned popup
window. This is an rwg control, styled and rendered by the engine.

```html
<button id="save" type="split" menu="save-menu">Save</button>
<menu id="save-menu" popup aria-label="Save options">
  <li>Choose an action</li>
  <li value="save-as"><span>Save as...</span></li>
  <li value="save-copy">Save a copy</li>
  <li value="export" disabled>Export</li>
</menu>
<script>
  document.querySelector("#save").on("click", () => saveDocument());
  document.querySelector("#save").on("command", event => {
    runCommand(event.detail.value);
  });
</script>
```

The button is an action button: it does not implicitly submit its form.
Use rich caption children as with other buttons. `input[type=split]` and
ToggleSplitButton are not supplied.

## Menu items and command fallback

An immediate `menu > li` or an element with `role="menuitem"` is a command
item. Text and icons inside it activate the nearest item. An unmarked
interactive child, such as an input or its own button, keeps its own action.
Disabled items do not activate.

An immediate `menu > li` without a `value` attribute automatically receives
`disabled`. Adding `value` removes only this automatic disable. An explicit
author `disabled` survives, including an explicit write while the automatic
attribute is already present. `value=""` is a valid value. An explicit
`role="menuitem"` does not need `value`; its command value defaults to `""`.
Style non-form menu items with `[disabled]`; `:disabled` retains its existing
form-control semantics.

The item's ordinary `click` follows the full DOM propagation path before
the engine closes the activated popup and sends `command` to its owner.
Use a delegated click for custom handling:

```js
document.on("click", "#save-menu > li[value=save-as]", function(event) {
  event.preventDefault();
  showSaveAsDialog();
});
```

Here `this` is the matching item; `event.target` can be its nested span,
and `event.currentTarget` remains `document`. `preventDefault()` suppresses
the fallback `command`, while the menu still closes. Merely installing a
listener, calling `stopPropagation()`, or returning a value does not suppress
it. Calling `closePopup()` alone also does not cancel a pending command.

## Lifecycle and DOM identity

The root remains at its authored position in the same DOM. Its node IDs,
parents, listeners, components and edited values survive closing/reopening.
It must carry `popup`, be connected, be outside the owner, and must not
contain the owner. The owner must be rendered, visible and interactive.
Only one SplitButton popup is active in a document at once.

| Event on the popup root | Meaning | Cancelable |
| --- | --- | --- |
| `beforepopup` | Before measurement and native creation; synchronous DOM changes are included in sizing. | Yes |
| `popupopened` | The host has created the window and prepared its size and layout. | No |
| `popupclosed` | The native popup instance has closed. | No |

All three bubble. `popupopened` does not promise completed images or screen
presentation. Failed creation emits no opened/closed pair. A delayed close
notification for an old instance is suppressed if the same root has already
reopened, so `popupclosed` never observes that root as currently open.

While open, the owner matches `:owns-popup` and the root matches `:popup`.
Select uses the same lifecycle and states, with events targeting the
original select rather than its generated root; see [Select](/guides/select/).
These states clear immediately on logical close, before native destruction.
They are independent from the presence of the `popup` marker attribute.
Select uses the same events, targeting its permanent owner; see
[Select controls](/guides/select/).

```js
document.on("beforepopup", "#save-menu", function(event) {
  if (!canShowActions()) event.preventDefault();
});
document.on("popupopened", "[popup]", function() {
  console.log("Opened", this.id);
});
```

## Editable HTML

The referenced root may be an ordinary panel, with existing text controls
and arbitrary HTML:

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
  document.on("click", "#close-settings", function() {
    this.closest(":popup")?.closePopup();
  });
</script>
```

`closePopup()` returns whether this root was open. Repeated closes return
`false`. Because the root stays an ancestor in the DOM, `closest(":popup")`
finds it from a nested button or editor while it is open.

The popup uses an activatable borderless window and the normal text-control
IME, clipboard, caret and selection machinery. It does not hold mouse
capture for its whole lifetime. Native IME candidate UI is left to the OS.

## Nested popups

A SplitButton or select inside an open panel opens a child without closing
the panel. Authored popup roots keep their DOM parents; the opener determines
the active parent window even when the child root is elsewhere in the document.
`closest(":popup")` finds the nearest actual open root in the DOM.

Escape and `closePopup()` on a child close only that child and restore a usable
opener when focus stayed inside. Closing, removing or disabling an ancestor
closes its descendants first. A command closes its own popup; close an outer
panel explicitly when that command should finish the whole interaction.
Opening a sibling replaces the previous child branch. An unrelated opener
replaces the chain. Outside interaction within an ancestor dismisses only its
descendants; outside the full chain dismisses all. Native outside presses
retain their existing consumption behavior.

Rust hosts can inspect `Document::popup_parent(root)`, dismiss all with
`close_popups()`, or close one branch with `close_popup(root)`.
`popup()` returns the top SplitButton controller; `select_picker()` reports
the optional select list above it. Readiness and destruction callbacks stay
bound to each instance serial. If native destruction acknowledges a parent
first, its closed notification waits for the children. Native macOS behavior still needs runtime
verification on that platform.

## Keyboard, focus and accessibility

| Action | Result |
| --- | --- |
| Enter / Space on the closed SplitButton | Main action. |
| F4 / Alt+Down on the owner | Toggle popup. |
| Up / Down, Home / End on menu items | Navigate enabled visible items. |
| Enter / Space on a menu item | Ordinary click, then command fallback. |
| Escape in the popup | Close unless composition or an editor consumed the key. |
| Tab in a command-only menu | Close and continue from the owner. |
| Tab in mixed content | Visit normal controls; at a boundary close and continue in the page. |

Keyboard opening honors a usable `autofocus`, otherwise the first enabled
visible control/item, or the root when none exists. Pointer opening preserves
DOM focus and does not automatically focus a control or menu item.
Accessibility Expand uses keyboard-style opening. Rust opening follows the
last key/pointer input.

The current item has the existing `:kbd-hover` state. Pointer movement and
arrow keys update this one item; hovering a command does not focus it or
take focus from an editor. Repeated pointer coordinates after repaint or
scrolling leave the keyboard's choice alone. Arrow keys also enter a menu
opened by pointer, and Enter/Space activate its current command.

Closing clears the current state from the retained tree and restores a usable owner
if focus remained inside; focus already moved elsewhere is retained.
Outside interaction, disabling/removing the owner, and owner geometry
changes also dismiss the popup. Submenus and detached popup roots are not
supported in this increment.

Windows UI Automation exposes SplitButton with both Invoke and
ExpandCollapse patterns. Disabled buttons retain their type and patterns
but refuse actions. Menu/MenuItem and authored panel/editor roles appear in
the popup's own accessibility tree. `dir="rtl"` moves the arrow to the left
and aligns the popup's right edge to its owner, constrained to the monitor
work area. Near a screen edge the popup can flip above the button.

## Styling and Rust hosts

The built-in light/dark themes supply defaults. The primary region uses
`:primary-hover` and `:primary-active`; the arrow is the existing virtual
part `arrow` with `hover`/`active` classes. The owner uses ordinary disabled
styling. Keep room for the arrow when overriding logical padding.

```css
button[type=split]:owns-popup { border-color: #2684ff; }
menu:popup { min-width: 200px; }
menu:popup > li:not([disabled]):kbd-hover { background-color: #ddeeff; }
```

`Document::open_popup(owner)`, `close_popup(root)` and `popup()` are the Rust
entry points. A custom host must enable window views and handle
`ViewRequest::Popup` / `PopupClose`, acknowledging creation with
`popup_opened`, failure with `popup_failed`, and destruction with
`popup_closed` using the supplied instance serial. Supplied native hosts do
this automatically. `CommandData.value` carries the Rust command payload.

Run the complete example with `cargo run -p rwg-example-split-button`.
