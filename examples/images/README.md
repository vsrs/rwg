# Images

```sh
cargo run -p rwg-example-images
cargo run -p rwg-example-images --no-default-features
cargo run -p rwg-example-images --no-default-features --features animated-gif
cargo run -p rwg-example-images --no-default-features --features animated-webp
```

The gallery enables `animated-gif` and `animated-webp` by default. The
first command plays blue GIF dots and orange WebP dots in both `<img>`
and CSS backgrounds. Assets are embedded. The second command shows static
first frames; the last two enable playback for just one format.

The `rwg` library leaves both animation features disabled by default; this
example opts in through its own default features.

WebP on Windows uses the installed WIC WebP codec (Microsoft WebP Image
Extension); macOS uses ImageIO. Other platforms and `portable-image` use
the existing portable decoder.
