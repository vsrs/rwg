# rwg.rs

The rwg documentation site: a getting-started track, core concepts, a
gallery of runnable examples, and the HTML/CSS reference. Built with Astro
Starlight; deployed at https://rwg.rs.

## Develop

Use Node.js 24 and the Rust toolchain from the [project README](../README.md). Run these commands in `site/`.

```sh
npm ci
npm run api       # build the Rust API before the first local preview
npm run dev       # local preview on 127.0.0.1
```

## Verify

```sh
npm run check     # types and content
npm run build     # Rust API, static site, internal links and sitemaps
npm test          # Markdown imports, canonical URLs, release and feature tables
npm run verify    # npm test, npm run check and npm run build
cargo test --manifest-path examples/Cargo.toml --workspace --all-targets
```

Starlight generates canonical links for the docs. The build exposes its
URL list as `/sitemap.xml` and keeps the original `/sitemap-index.xml`
and `/sitemap-0.xml` available. `npm run api` adds canonical links to
rustdoc and writes `/sitemap-api.xml`. Redirects point to their target's
canonical URL. Both sitemaps exclude redirects and the error page. The build moves the custom 404 page to
`/404.html` for GitHub Pages.

The build checks both lists against the HTML in `dist/` and checks that
`robots.txt` advertises both sitemaps.

## Examples

The code the pages quote lives in `examples/` as a separate cargo
workspace with path dependencies on the engine crates:

```sh
cd examples
cargo run -p rwg-docs-hello      # section 1.3
cargo run -p rwg-docs-headless   # sections 1.4, 2.1
cargo run -p rwg-docs-bridge     # section 2.7
cargo run -p rwg-docs-native     # sections 1.2, 2.4, 2.6 (no JavaScript)
cargo test -p rwg-docs-native    # the custom CSS function, headless
cargo run -p rwg-docs-bridge --example component-lifecycle
cargo test -p rwg-docs-bridge --example component-lifecycle
cargo run -p rwg-docs-bridge --example conditional-updates
cargo test -p rwg-docs-bridge --example conditional-updates
```

Prefer importing complete listings from their example files:

````md
```rust file="examples/hello/src/main.rs" strip-leading-docs
```
````

Paths are relative to site/. The file supplies the block's contents. Imports run at
build time, before highlighting and placeholder substitution. Source edits
invalidate cached article HTML and refresh dependent articles in dev mode.

- `lines="5-18"` selects an inclusive range, numbered from 1 in the original
  file, before stripping comments. `lines="4-"` continues through EOF,
  `lines="-4"` starts at the first line, and `lines="5"` selects one line.
- `strip-leading-docs` removes the initial `//!` comments and leading blank
  lines. Without it, comments stay. Other comments are preserved.
- Existing highlighting options such as `title="src/main.rs"` still work.
- Missing files, invalid ranges and paths outside site/
  fail the build instead of producing an empty or truncated listing.

## Conventions

- English, ASCII punctuation only.
- Pages teach; they don't restate API signatures the Rust docs already
  carry. Link pages with trailing-slash absolute paths (`/concepts/the-frame/`).
- API mentions in prose link to their reference entry: CSS properties and
  selectors to the CSS section, elements and attributes to the HTML
  section. Link Rust API entries under /api/rwg/.
- No ADR references in site pages; decisions are background reading
  for authors, not content for readers.
- No "Where next" sections: a page ends with its content. Navigation
  is the sidebar's and the prev/next pager's job, not the prose's.
- The rwg version and contact email live in `site.config.mjs`. Reference
  them in pages as `{{rwgVersion}}` / `{{contactEmail}}` (works in prose,
  code blocks and link URLs); `plugins/remark-placeholders.mjs`
  substitutes them at build time. Never hardcode the version in a page.
  When cutting a release, update the site package and lockfile, both
  README installation commands and the workspace version together.
  `npm test` reads Cargo metadata to verify the version, dependency
  examples and default and optional feature tables.

## GitHub Pages

[Site workflow](../.github/workflows/pages.yml) verifies pull requests and
publishes `site/dist/` from `main` on push or manual dispatch. The Windows
build includes Windows-specific API entries. Rustdoc reflects the host and
enabled features of that build.
