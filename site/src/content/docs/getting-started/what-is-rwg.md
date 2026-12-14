---
title: What is rwg?
description: rwg is a desktop UI engine written in Rust. Build interfaces with HTML, CSS, and JavaScript, and let rwg render them in a native window.
done: yes
---

rwg is a **UI engine written in Rust**. You describe an interface with **HTML**, style it with **CSS**, and make it interactive with **JavaScript**. The engine parses the document, computes styles, performs layout, and paints the result into a native application window. No browser is involved.

## Why rwg exists

HTML, CSS, and JavaScript provide a flexible and productive way to build user interfaces. Using these technologies in desktop applications, however, typically involves a browser engine, with its associated memory consumption, disk footprint, and API surface.

Using a system-provided WebView reduces the application bundle size but does not eliminate the overhead of running a browser engine. Both WebView2 on Windows and WKWebView on macOS use separate browser processes and maintain their own caches and storage. On Windows, for example, an application's WebView2 user data directory alone can exceed 200 MB.

A small executable does not necessarily mean a small application footprint.

On embedded platforms, a system WebView may not be available at all, and running a full browser engine may be impractical due to limited memory, storage, and processing power.

rwg provides a native UI engine based on HTML, CSS, and JavaScript without a dependency on a browser runtime. Its design focuses on the requirements of desktop applications and resource-constrained systems:

- **Built in Rust.** The engine, controls, and window hosts are implemented in Rust: memory-safe, compiled, and single-threaded by design - heavy work still runs on other threads and posts results back through [`DocumentRemote`](/concepts/rust-bridge/#heavy-work-and-other-threads).
- **JSX out of the box.** JavaScript runs in an embedded QuickJS runtime with built-in JSX parsing, allowing developers to write interactive interfaces and reusable components without transpilers or bundlers.
- **Native rendering.** rwg uses the operating system's own text and graphics stacks: Direct2D and DirectWrite on Windows, CoreGraphics and CoreText on macOS, delivering native-quality text rendering without shipping a separate graphics stack.
- **Accessibility and internationalization by design.** [Accessibility](/guides/accessibility/), [right-to-left layout and bidirectional text](/guides/rtl/) (RTL and BiDi), and [input methods](/concepts/keyboard-and-ime/) (IME) have shaped rwg's architecture from the start. The engine exposes document semantics to screen readers, mirrors layouts, and keeps caret movement and selection aligned with mixed-direction text.
- **Small binary footprint.** On Windows x64, the [minimal checkbox example](/getting-started/installation/#build-a-minimal-native-window) produced a **1.75 MB** release executable with only the Windows host enabled and a **3.55 MB** executable with the default features, including JavaScript.
- **Memory efficiency.** Computed styles are interned and shared among elements with identical styles. Tag, attribute, and class names use compact strings with inline storage for short names. Infrequently used properties are stored in shared structures. Decoded images are shared across documents within a configurable cache budget (64 MiB by default), and long content, such as textarea lines and log views, is virtualized to minimize the memory footprint of rendering.
- **Extensibility.** Custom behaviors, rendering, CSS functions, and Rust integration allow developers to extend the engine beyond its built-in capabilities without abandoning the declarative HTML and CSS model.

rwg draws inspiration and some design ideas from [HTMLayout](https://terrainformatica.com/htmlayout/) and [Sciter](https://sciter.com/), created by [c-smile](https://github.com/c-smile). These projects demonstrated years ago that HTML and CSS could be used to build desktop interfaces without embedding a full browser engine. However, rwg is an independent project with its own architecture and API. API compatibility with Sciter is not a goal.

## What rwg is not

Understanding these boundaries up front helps clarify which features are intentionally outside the engine's scope:

- **Not a browser.** There are no browser tabs, navigation mechanisms, or same-origin policy. Your application supplies the document directly; there is no browser layer between your application and its UI.
- **Not the whole web platform.** The DOM and CSS surface focuses on what desktop interfaces need rather than everything a browser implements. JavaScript is intended for UI logic, not as a general-purpose application runtime. APIs for direct filesystem access, networking (`fetch()`, WebSockets), and persistent storage are intentionally outside the engine's scope. Such capabilities are provided by the Rust host through [the Rust bridge](/concepts/rust-bridge/).
- **Not a traditional widget toolkit.** Instead of building interfaces by instantiating widget objects, you describe them declaratively using HTML and CSS. Native behaviors turn elements like `<input>` into functional controls. You can also implement custom behaviors to extend element functionality, handle interaction, and provide custom rendering. See [events and behaviors](/concepts/events-and-behaviors/).

## A desktop engine first

rwg is built for desktop applications, and a significant part of the engine is dedicated to the window itself, not just the document it contains:

- **Title bars** - standard system title bars, fully custom HTML title bars, or HTML content combined with native window buttons. Platform-specific window materials, such as Mica, acrylic, and macOS title bar materials, can be applied to both the title bar and individual boxes. See [window title and chrome](/html/window-chrome/).
- **Dialogs** - modal and modeless dialogs displayed either as in-page overlays or in separate native OS windows, with a form model and structured results. See [dialogs](/html/dialogs/). Native file and folder pickers are also available through [system dialogs](/html/dialogs/#system-file-and-folder-dialogs).
- **Native popups** - menus and arbitrary interactive HTML content hosted in owned, non-activating OS windows that are not constrained by the parent window's bounds. See [popups and menus](/html/popups/).
- **Tooltips** - plain text, rich HTML, and on-demand tooltips styled using the document's own CSS. See [tooltips](/html/popups/#tooltips).

These are first-class engine features, not additions implemented separately by the host. The same CSS and event model extends to title bars, popup windows, and tooltips.

## How an rwg application is put together

Every rwg application follows the same basic structure:

1. **A Rust host** creates windows and runs the event loop. A minimal host requires just one line: `rwg::run_window("title", html)`.
2. **A document** - your HTML, CSS, and JavaScript - describes the interface. It is managed by the engine on the UI thread.
3. **The bridge** connects the two: JavaScript calls Rust functions that you expose, Rust listens for document events, and both operate within the same event loop.

[Your first window](/getting-started/first-window/) and [Anatomy of a project](/getting-started/project-structure/) walk you through the first two pieces. [Core concepts](/concepts/documents-and-host/) explain how they work, while [the Rust bridge](/concepts/rust-bridge/) covers the third.

**JavaScript is optional.** The engine can be compiled without its scripting runtime, allowing an application to drive the entire UI from Rust using native event listeners, behaviors, and custom CSS functions. Styling, layout, and native controls remain available; capabilities such as grid and textarea retain their own independent feature switches. See [building without JavaScript](/concepts/scripting/#building-without-javascript).

## Where rwg runs

| Platform | Host |
|---|---|
| Windows | Win32, Direct2D / DirectWrite - the most mature host |
| macOS | AppKit, CoreGraphics / CoreText - a newer host with the same core feature set |
| Linux / Embedded | Under development, not yet publicly available |

Both published hosts share the same core capabilities: IME text input, accessibility (UI Automation on Windows and VoiceOver on macOS), RTL and bidirectional text support, and custom title bars with platform-specific window materials. Application code and document markup remain platform-independent.

Optional capabilities are controlled through Cargo features, all enabled by default: `a11y`, `rtl`, `bidi`, `grid`, `textarea`, `script`, `system-dialogs`, `system-drag-drop`, and `animated-gif`. Disable features you do not need to reduce binary size. See [choosing features](/getting-started/installation/#choosing-features).

Animated image playback\* uses WIC on Windows and ImageIO on macOS by default. The `portable-image` feature selects the portable decoder on both platforms. Other targets use the portable decoder.

\* Animation requires `animated-gif` (on by default) or `animated-webp`. With playback disabled, a decoder that supports the format can still display a static image.

**Built with embedded systems in mind.** rwg is designed for resource-constrained devices as well as desktop workstations: a [JavaScript-free build option](/concepts/scripting/#building-without-javascript) with native controls, memory-efficient interned styles and compact strings, a bounded resource cache, and a single-threaded core with no dependency on an asynchronous runtime.

**Portable by design.** The DOM, CSS, layout, and scripting layers are independent of the windowing and rendering backends. The core engine is tested headlessly across multiple platforms, making it suitable for automated testing and continuous integration without a graphical environment.

**New platforms and custom ports.** rwg's architecture is not tied to desktop operating systems. It is designed to accommodate additional platforms, including embedded systems, Android, iOS, WebAssembly, and specialized hardware.

Development of new platform ports is driven by funded projects and commercial partnerships. If you need rwg on a platform that is not currently supported, [get in touch](mailto:{{contactEmail}}) to discuss technical requirements, feasibility, development funding, and long-term maintenance.

## How these docs are organized

- **[Getting started](/getting-started/installation/).** Install the toolchain, open your first window, and learn how an rwg project is structured.
- **[Core concepts](/concepts/documents-and-host/).** Understand the engine's architecture: documents, the frame pipeline, layout, styling, events, scripting, and the Rust bridge. Read this before building a full application.
- **[Tutorial](/tutorial/).** Build a complete calculator application step by step, starting with an empty window and ending with a polished, keyboard-driven desktop app.
- **Reference: [HTML](/html/elements/) and [CSS](/css/applying/).** Detailed documentation of supported elements, forms, dialogs, popups, window chrome, selectors, properties, values, and at-rules.
- **[Script](/script/dom-api/), [native integration](/native/application/), and [guides](/guides/debugging/).** References and task-oriented pages cover scripting, native services, and application development.

These docs assume a basic knowledge of HTML, CSS, and JavaScript. Rust is required only for the host-side code, which is introduced as needed.

Runnable examples live under `site/examples/`, with their own Cargo workspace and headless tests. Build and test them with `cargo test --manifest-path site/examples/Cargo.toml --workspace --all-targets`.
