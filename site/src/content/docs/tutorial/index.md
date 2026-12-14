---
title: Build a calculator
description: Seven runnable steps from a button grid to a keyboard-driven calculator with a Rust math service.
---

Build a desktop calculator with a four-column keypad and a small set of scientific operations. Each step runs on its own. By the end, you can calculate a power, take the logarithm of the result, and switch between mouse and keyboard without losing the current entry.

From the repository root, enter `site/examples` once. All seven commands below use that directory. The [example host](https://github.com/vsrs/rwg/blob/main/site/examples/bridge/examples/calculator.rs) combines the files for the step you select and opens a native window. Edit a file, close the window and rerun the command to try your changes.

## 1. Put the keys on screen

```sh
cargo run -p rwg-docs-bridge --example calculator -- 1
```

Start with [buttons](/html/forms/#buttons) in reading order. Each label doubles as the command for its key. The display starts at zero. The empty containers above and below it leave places for the previous operation and for a small function component.

```html file="examples/bridge/examples/calculator/page.html"
```

At this step the buttons respond visually to clicks and the display stays at zero. Keep the outer section in place throughout the tutorial. A single listener on it will handle both the original buttons and the ones added later.

## 2. Lay out four columns

```sh
cargo run -p rwg-docs-bridge --example calculator -- 2
```

Give the keypad a fixed width and use [Grid](/guides/grid/) to divide the available space after gaps. The buttons fill their cells. Using `border-box` includes the native control padding in the specified height.

```css file="examples/bridge/examples/calculator/layout.css"
```

The C key spans all four tracks. The test checks its width against the 300px keypad. Try removing `width: 100%` from the button rule to see the difference between track width and control width.

## 3. Enter numbers and compute a result

```sh
cargo run -p rwg-docs-bridge --example calculator -- 3
```

Try `7 + 5 =`. The display should show 12. C clears the operation. This calculator evaluates one operation at a time, so `2 + 3 * 4 =` gives 20. There is no expression parser.

The input handler tracks the text being entered, the left operand, a pending operator and whether the next digit starts a new entry. Keeping the input as text preserves a trailing decimal point. Convert to a number only when using an operand.

```js file="examples/bridge/examples/calculator/input.js"
```

The [delegated listener](/script/events/#listeners) uses a regular function. Inside it, `this` refers to the matched button. The calculation itself has no DOM dependencies. Its switch also contains the operations we will put on screen in step 5.

```js file="examples/bridge/examples/calculator/arithmetic.js"
```

A nonfinite result displays Error. Try `1 / 0 =`, then type a digit to start again. The display rounds to 12 significant digits, which also keeps a calculation such as `0.1 + 0.2` readable.

## 4. Share one input path with the keyboard

```sh
cargo run -p rwg-docs-bridge --example calculator -- 4
```

Listen for [keydown](/concepts/keyboard-and-ime/) on the document. Use `event.key` for the character the user typed. Pass the translated command to the same `press` function and suppress the default action only for handled keys.

```js file="examples/bridge/examples/calculator/keyboard.js"
```

Type 2, click `*` and `3`, then press Enter. The display should show 6. Escape clears it. Tab still moves focus between controls.

## 5. Add a compact scientific keypad

```sh
cargo run -p rwg-docs-bridge --example calculator -- 5
```

Use a [JSX function component](/script/components/#stateless-function-components) for the two short rows. A single patch adds the buttons to the existing section. The listener from step 3 already covers them.

```jsx file="examples/bridge/examples/calculator/science.js"
```

| Keys | Result | Meaning |
| --- | --- | --- |
| `2 ^ 3 =` | 8 | Raise the left operand to a power. |
| `0 - 4 = abs` | 4 | Take the absolute value of the current number. |
| `0 cos` | 1 | sin, cos and tan use radians. |
| `1 ln` | 0 | Natural logarithm. |
| `100 log10` | 2 | Base-ten logarithm. |

Power takes two operands. The other functions act immediately on the displayed number. Try `0 ln` to check the error path.

## 6. Move the math into Rust

```sh
cargo run -p rwg-docs-bridge --example calculator -- 6
```

Keep the keypad and input logic. Register a synchronous [Rust service](/concepts/rust-bridge/#rust-functions-callable-from-scripts) before loading the page. It accepts a command and two numeric arguments. Unary operations ignore the second number.

```rust file="examples/bridge/examples/calculator.rs" lines="1-31"
```

For this step, replace the JavaScript arithmetic switch with the following adapter. It displays the last operation on one line and translates a null result into the same error path used in step 3.

```js file="examples/bridge/examples/calculator/bridge.js"
```

Repeat `7 + 5 =`. You should see the operation above the result. The bridge only performs short calculations on the UI thread.

## 7. Fit the window and test the finished app

```sh
cargo run -p rwg-docs-bridge --example calculator -- 7
```

Let the window follow the height of the page and opt into [light and dark themes](/guides/themes/). The 336px width includes 18px of padding on each side of the keypad. The equals button changes color smoothly when the user has no preference for reduced motion.

```css file="examples/bridge/examples/calculator/theme.css"
```

The host below selects the files for a lesson. With no step argument it opens the finished calculator. The compiler embeds the files in the executable.

```rust file="examples/bridge/examples/calculator.rs" lines="33-70"
```

Run the behavior checks and build the release example.

```sh
cargo test -p rwg-docs-bridge --example calculator
cargo build --release -p rwg-docs-bridge --example calculator
```

The [headless tests](/guides/testing-ui/) click real buttons, send keys, measure the clear button and compare JavaScript and Rust results. Check the native window separately for text clipping, focus and contrast in each theme.
