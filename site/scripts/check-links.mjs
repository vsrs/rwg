// Verify every internal href in dist/ resolves to a built page or asset,
// and every #fragment to an id in the target page. Runs after
// `astro build`; exits non-zero listing every broken target.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../dist/', import.meta.url));
const html = [];
(function walk(dir) {
  for (const name of fs.readdirSync(dir)) {
    const p = path.join(dir, name);
    if (fs.statSync(p).isDirectory()) walk(p);
    else if (name.endsWith('.html')) html.push(p);
  }
})(root);

const ids = new Map();
for (const file of html) {
  const src = fs.readFileSync(file, 'utf8');
  ids.set(file, new Set([...src.matchAll(/ id="([^"]+)"/g)].map((m) => m[1])));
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
