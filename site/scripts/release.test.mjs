import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync, readdirSync } from 'node:fs';
import { resolve } from 'node:path';
import test from 'node:test';
import { siteConfig } from '../site.config.mjs';

const site = resolve(import.meta.dirname, '..');
const docs = resolve(site, 'src/content/docs');
const read = file => readFileSync(file, 'utf8');
const { packages } = JSON.parse(execFileSync('cargo', [
  'metadata', '--no-deps', '--locked', '--format-version', '1',
], { cwd: resolve(site, '..'), encoding: 'utf8', maxBuffer: 8 * 1024 * 1024 }));
const { version, features } = packages.find(pkg => pkg.name === 'rwg');

test('site and application instructions use the workspace release', () => {
  assert.equal(siteConfig.rwgVersion, version);
  assert.equal(JSON.parse(read(resolve(site, 'package.json'))).version, version);
  for (const file of ['../README.md', '../crates/rwg/README.md']) {
    assert.ok(read(resolve(site, file)).includes('cargo add rwg@' + version), file);
  }
  for (const file of readdirSync(docs, { recursive: true })) {
    if (!/\.mdx?$/.test(file)) continue;
    for (const line of read(resolve(docs, file)).split(/\r?\n/)) {
      if (!/^(?:rwg(?:-[\w-]+)?\s*=|cargo add rwg\b)/.test(line)) continue;
      assert.ok(line.includes('{{rwgVersion}}'), file + ': ' + line);
      if (!/^rwg\s*=/.test(line)) continue;
      const list = line.match(/(?:^|[ ,])features\s*=\s*\[([^\]]*)\]/)?.[1] ?? '';
      for (const [, name] of list.matchAll(/"([^"]+)"/g)) {
        assert.ok(Object.hasOwn(features, name), file + ': ' + name);
      }
    }
  }
});

test('installation lists all facade features with their effective defaults', () => {
  const text = read(resolve(docs, 'getting-started/installation.mdx'));
  const defaults = new Set(features.default);
  for (const name of defaults) {
    for (const dep of features[name]) {
      if (Object.hasOwn(features, dep)) defaults.add(dep);
    }
  }
  const tables = text.split('Default features:')[1].split('## Build')[0]
    .split('Optional features, off by default:');
  const rows = table => [...table.matchAll(/^\| ([^|]+)\|/gm)]
    .flatMap(([, cell]) => [...cell.matchAll(/`([\w-]+)`/g)].map(match => match[1])).sort();
  assert.deepEqual(rows(tables[0]), [...defaults].sort());
  assert.deepEqual(rows(tables[1]), Object.keys(features)
    .filter(name => name !== 'default' && !defaults.has(name)).sort());
});
