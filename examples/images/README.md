# Images

Load embedded images through `app://` URLs. Compare natural dimensions
with CSS sizing and see how a small image tiles across a background.

<img src="../../site/public/gallery/images.png" width="800" alt="A tiled orange stripe pattern above PNG, JPEG and GIF sizing examples">

## Run

```sh
cargo run -p rwg-example-images
cargo run -p rwg-example-images --no-default-features
cargo run -p rwg-example-images --no-default-features --features animated-gif
cargo run -p rwg-example-images --no-default-features --features animated-webp
```

The first command plays blue GIF dots and orange WebP dots in both `<img>`
and CSS backgrounds. The second and third commands play GIFs and show
the first frame of each WebP. The last command restores WebP playback.
GIF playback stays on in all four cases because the example depends on
`rwg` with its default features, including `animated-gif`.

WebP on Windows uses the installed WIC WebP codec (Microsoft WebP Image
Extension); macOS uses ImageIO. Other platforms and `portable-image` use
the existing portable decoder.
