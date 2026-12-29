---
title: Images
description: Images in rwg - img elements, CSS backgrounds, formats and decoders, animated GIF/WebP, and sizing behavior.
---

Images load through the resource pipeline ([resources](/native/resources/)) and decode with the platform's own engine. This page covers using them and the exact boundaries.

## `<img>`

```html
<img src="app:///icons/save.png" alt="Save">
```

- **Intrinsic sizing:** with no CSS size, an `<img>` takes its decoded natural size; with one dimension set, the other follows the aspect ratio. While the image loads, the element reserves what it can; when the decode lands, the document **relayouts** and the real size appears.
- **In a line of text** an image is an atomic inline box - it wraps whole and aligns by `vertical-align`.
- **Paint** stretches the image into its content box (`object-fit: fill` behavior; other `object-fit` values are not implemented). No `<picture>` / `srcset` yet.

### Image readiness

Read [`naturalWidth` and `naturalHeight`](/script/dom-api/#images) for decoded pixel dimensions before CSS scaling. Both are zero until decoding succeeds. An empty source or a failed request can also set `complete` to true.

Attach [`load` and `error` listeners](/script/events/#images) directly to the image before changing `src`. These events do not bubble. Cached images also deliver their events during a frame. Use `currentSrc` to inspect the resolved URL.

## CSS backgrounds

```css
.card { background-image: url("app:///textures/paper.png"); }
.hero { background-image: linear-gradient(to right, #0008, #0002); }
```

`background-image` takes `url(...)` (natural size, tiled from the top-left, clipped to the border radius) or a gradient (`linear-gradient`, `radial-gradient` with shape/size/position). Not implemented: `background-size`, `background-position`, `background-repeat`, `conic-gradient`. Gradients are covered in [visual properties](/css/visual-properties/#backgrounds).

## Formats and decoders

Decoding uses the OS where it can: **WIC** on Windows, **ImageIO** on macOS - the same pixels other apps show, no codecs in your binary. Elsewhere (and with the `portable-image` feature everywhere) the `image` crate decodes PNG, JPEG, GIF, WebP, and BMP.

## Animated GIF and WebP

With `animated-gif` (on by default) or `animated-webp`, animation plays in `<img>` and CSS backgrounds:

- Decoding and frame compositing happen **on the resource worker** - the UI thread never chews frames; decoded frames are shared across documents, and each document runs its own timeline.
- The engine wakes at frame boundaries and patches only the animated commands in the retained display list - an animated avatar doesn't repaint the page.
- Without the feature, the format shows its static first frame.

## Sizing advice

- Give explicit `width`/`height` (or aspect-ratio-friendly one-dimension sizing) for images in tight layouts - it avoids the relayout jump when the decode lands.
- Prefer `app://` or embedded assets for UI chrome; `file://`/`http(s)://` work through their scheme features.
- Decoded images share one cache across documents under the host's budget (64 MiB default) - big hero images count twice (bytes + pixels).
