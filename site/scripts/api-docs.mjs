// The Rust API reference for the site: rustdoc of `rwg` and the rwg crates
// it builds on, copied to public/api (not in git) before
// `astro build`, which copies it like any public file. The crates say
// `#![doc(html_no_source)]`: their sources are in the repository, not on the
// site. Built in a target directory of its own, so the docs hold these
// crates and nothing a developer's `cargo doc` left behind.
import { execFileSync } from 'node:child_process';
import { cp, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import { extname, relative, resolve, sep } from 'node:path';
import { pageUrl, redirectUrl, sitemapXml } from './canonical.mjs';

const site = resolve(import.meta.dirname, '..');
const repo = resolve(site, '..');
const target = resolve(repo, 'target', 'site-api');
const out = resolve(site, 'public', 'api');

// `rwg` and every rwg crate under it; not the vendored rquickjs copies
// (their types don't appear in rwg's API, links to crates.io crates go to
// docs.rs)
const features = [
  'table', 'vtree', 'vsync', 'native-modules', 'js-macros', 'rust-embed',
  'scheme-http', 'scheme-file', 'ua-themes', 'animated-webp',
].map((feature) => 'rwg/' + feature);
const crates = [
  'rwg', 'rwg-clipboard', 'rwg-css', 'rwg-diagnostics', 'rwg-dom', 'rwg-engine',
  'rwg-geom', 'rwg-gfx', 'rwg-image', 'rwg-immersive', 'rwg-layout', 'rwg-paint',
  'rwg-resources', 'rwg-script', 'rwg-text', 'rwg-value', 'rwg-win', 'rwg-mac', 'rwg-logview', 'rwg-js-compiler',
];

execFileSync(
  'cargo',
  ['doc', '--locked', '--no-deps', '--features', features.join(','), '--target-dir', target,
    ...crates.flatMap(c => ['-p', c])],
  { cwd: repo, stdio: 'inherit', env: { ...process.env, RUSTDOCFLAGS: '-D warnings' } },
);

await rm(out, { recursive: true, force: true });
await cp(resolve(target, 'doc'), out, { recursive: true });
// `html_no_source` leaves rustdoc's `src` directory empty; but an item one
// crate re-exports from another keeps a "Source" link into the other's
// sources: take those out too
await rm(resolve(out, 'src'), { recursive: true, force: true });
async function walk(dir) {
  const entries = await readdir(dir, { withFileTypes: true });
  return (await Promise.all(entries.map(e => e.isDirectory() ? walk(resolve(dir, e.name)) : [resolve(dir, e.name)]))).flat();
}
// rustdoc has no index page of its own on stable: /api/ opens the facade
await writeFile(resolve(out, 'index.html'), `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>rwg Rust API</title>
<meta http-equiv="refresh" content="0; url=rwg/">
</head>
<body><a href="rwg/">The rwg Rust API</a></body>
</html>
`);
const urls = [];
for (const file of (await walk(out)).filter(f => extname(f) === '.html')) {
  const html = await readFile(file, 'utf8');
  const url = pageUrl('api/' + relative(out, file).split(sep).join('/'));
  const redirect = redirectUrl(html.slice(0, html.indexOf('</head>')), url);
  if (!redirect) urls.push(url);
  const canonical = (redirect ?? url).replaceAll('&', '&amp;');
  const page = html
    .replace(/<a class="src[^"]*" href="[^"]*">Source<\/a>/g, '')
    .replace('</head>', `<link rel="canonical" href="${canonical}"><link rel="sitemap" href="/sitemap-api.xml"></head>`);
  await writeFile(file, page);
}
await writeFile(resolve(site, 'public/sitemap-api.xml'), sitemapXml(urls));
console.log('Rust API reference copied to public/api');
