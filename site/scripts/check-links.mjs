// Verify every internal href in dist/ resolves to a built page or asset,
// and every #fragment to an id in the target page. Runs after
// `astro build`; exits non-zero listing every broken target.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { siteOrigin } from '../site.config.mjs';
import { checkSitemap, pageUrl, redirectUrl } from './canonical.mjs';

const root = fileURLToPath(new URL('../dist/', import.meta.url));
const html = [];
(function walk(dir) {
  for (const name of fs.readdirSync(dir)) {
    const p = path.join(dir, name);
    if (fs.statSync(p).isDirectory()) walk(p);
    else if (name.endsWith('.html')) html.push(p);
  }
})(root);

function checkLink(head, rel, expected, file) {
  const links = [...head.matchAll(/<link\b[^>]*>/gi)]
    .map(([tag]) => tag)
    .filter(tag => tag.match(/\brel="([^"]+)"/i)?.[1] === rel);
  const href = links[0]?.match(/\bhref="([^"]+)"/i)?.[1].replaceAll('&amp;', '&');
  if (links.length !== 1 || href !== expected) {
    throw new Error(`${file}: expected one ${rel} link to ${expected}, found ${links.join(' ')}`);
  }
}

const ids = new Map();
const docs = new Set();
const api = new Set();
const redirects = new Map();
for (const file of html) {
  const src = fs.readFileSync(file, 'utf8');
  ids.set(file, new Set([...src.matchAll(/ id="([^"]+)"/g)].map((m) => m[1])));
  const relative = path.relative(root, file).split(path.sep).join('/');
  const head = src.match(/<head\b[^>]*>([\s\S]*?)<\/head>/i)?.[1];
  if (!head) throw new Error(`${relative}: missing head`);
  const isApi = relative.startsWith('api/');
  const url = pageUrl(relative === '404.html' ? '404/' : relative);
  const redirect = redirectUrl(head, url);
  checkLink(head, 'canonical', redirect ?? url, relative);
  checkLink(head, 'sitemap', isApi ? '/sitemap-api.xml' : '/sitemap.xml', relative);
  if (redirect) redirects.set(url, redirect);
  else if (relative !== '404.html') (isApi ? api : docs).add(url);
}

for (const [url, target] of redirects) {
  if (!api.has(target)) throw new Error(`${url}: redirect to non-canonical API page ${target}`);
}
if (!ids.has(path.join(root, '404.html'))) throw new Error('Missing GitHub Pages error page');
const robots = fs.readFileSync(path.join(root, 'robots.txt'), 'utf8').split(/\r?\n/);
for (const [name, pages] of [['sitemap.xml', docs], ['sitemap-api.xml', api]]) {
  checkSitemap(name, fs.readFileSync(path.join(root, name), 'utf8'), pages);
  if (!robots.includes(`Sitemap: ${siteOrigin}/${name}`)) {
    throw new Error(`robots.txt: missing ${name}`);
  }
  console.log(`${name} ok (${pages.size} canonical URLs)`);
}

const skip = /^\/(pagefind|_astro)\//;
const missing = [];
for (const file of html) {
  const src = fs.readFileSync(file, 'utf8');
  for (const m of src.matchAll(/(?:href|src)="(\/[^"]*)"/g)) {
    const url = m[1];
    if (skip.test(url)) continue;
    const [pathname, fragment] = url.split('#');
    if (pathname !== '/') {
      const target = path.join(root, pathname);
      const page = fs.existsSync(target) && fs.statSync(target).isFile()
        ? target
        : path.join(target, 'index.html');
      if (!fs.existsSync(page)) {
        missing.push(`${url}  (linked from ${path.relative(root, file)})`);
        continue;
      }
      if (fragment && page.endsWith('.html') && !ids.get(page)?.has(fragment)) {
        missing.push(`${url}  (no such anchor; linked from ${path.relative(root, file)})`);
      }
    } else if (fragment && !ids.get(path.join(root, 'index.html'))?.has(fragment)) {
      missing.push(`${url}  (no such anchor; linked from ${path.relative(root, file)})`);
    }
  }
}

if (missing.length) {
  console.error('broken internal links:');
  for (const m of [...new Set(missing)]) console.error('  ' + m);
  process.exit(1);
}
console.log(`internal links ok (${html.length} pages checked)`);
