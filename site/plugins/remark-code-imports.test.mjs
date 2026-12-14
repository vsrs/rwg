import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { EventEmitter } from 'node:events';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { isAbsolute, join, relative, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import test from 'node:test';
import { createMarkdownProcessor } from '@astrojs/markdown-remark';
import { CODE_IMPORTS_KEY, remarkCodeImports, withCodeImports } from './remark-code-imports.mjs';
import { remarkPlaceholders } from './remark-placeholders.mjs';

const target = fileURLToPath(new URL('../target/', import.meta.url));

function fixture(t, source = '//! module docs\n\nfn main() {}\n') {
  mkdirSync(target, { recursive: true });
  const root = mkdtempSync(join(target, 'code-import-'));
  t.after(() => {
    const path = relative(target, root);
    assert.ok(!isAbsolute(path) && path && !path.startsWith(`..${sep}`));
    rmSync(root, { recursive: true, force: true });
  });
  writeFileSync(join(root, 'main.rs'), source);
  const render = async (meta = 'file="main.rs"', lang = 'rust', body = '') => {
    const processor = await createMarkdownProcessor({
      syntaxHighlight: false,
      remarkPlugins: [[remarkCodeImports, { root }], [remarkPlaceholders, { version: '1.2.3' }]],
    });
    return processor.render(`\`\`\`${lang} ${meta}\n${body}\n\`\`\``, {
      fileURL: pathToFileURL(join(root, 'article.md')),
      frontmatter: { title: 'Example', done: 'yes' },
    });
  };
  return { root, render };
}

test('imports Rust code, strips its leading docs and records a dependency', async (t) => {
  const { render } = fixture(t);
  const result = await render('file="main.rs" strip-leading-docs');
  assert.match(result.code, /fn main\(\) \{\}/);
  assert.doesNotMatch(result.code, /module docs|file=/);
  const { title, done, [CODE_IMPORTS_KEY]: imports } = result.metadata.frontmatter;
  assert.equal(title, 'Example');
  assert.equal(done, 'yes');
  assert.equal(imports.version, 1);
  assert.deepEqual(imports.files.map(({ path }) => path), ['main.rs']);
});

test('comments stay unless strip-leading-docs is requested', async (t) => {
  const { render } = fixture(t);
  assert.match((await render()).code, /\/\/! module docs/);
  assert.doesNotMatch((await render('file=main.rs strip-leading-docs')).code, /module docs/);
});

test('line numbers are inclusive and refer to the original CRLF/BOM source', async (t) => {
  const { render } = fixture(t, '\uFEFF//! header\r\n\r\nfn first() {}\r\nfn second() {}\r\n');
  const range = await render('file=main.rs lines="2-3" strip-leading-docs');
  assert.match(range.code, /fn first/);
  assert.doesNotMatch(range.code, /header|second/);
  assert.match((await render('file=main.rs lines="4"')).code, /fn second/);
  t.mock.method(console, 'error', () => {});
  await assert.rejects(render('file=main.rs lines="5"'), /within 4 source lines/);
});

test('keeps other comments and internal module docs', async (t) => {
  const { render } = fixture(t, '//! header\n\n/// Function docs\nfn main() {\n  //! inner docs\n}\n');
  const result = await render('file=main.rs strip-leading-docs');
  assert.doesNotMatch(result.code, /header/);
  assert.match(result.code, /Function docs/);
  assert.match(result.code, /inner docs/);
});

test('open ranges select through EOF or from the first source line', async (t) => {
  const { render } = fixture(t, 'one\ntwo\nthree\nfour\nfive\n');
  const tail = await render('file=main.rs lines="4-"');
  assert.match(tail.code, /four\nfive/);
  assert.doesNotMatch(tail.code, /one|two|three/);
  const head = await render('file=main.rs lines="-4"');
  assert.match(head.code, /one\ntwo\nthree\nfour/);
  assert.doesNotMatch(head.code, /five/);
  assert.match((await render('file=main.rs lines="5-"')).code, /five/);
  assert.match((await render('file=main.rs lines="-1"')).code, /one/);
});

test('other languages retain comments unless stripping is explicit', async (t) => {
  const { render } = fixture(t, '//! header\nconst value = 1;\n');
  assert.match((await render('file=main.rs', 'js')).code, /header/);
  assert.doesNotMatch((await render('file=main.rs strip-leading-docs', 'js')).code, /header/);
});

test('quoted paths, nested blocks and highlight metadata remain usable', async (t) => {
  const { root } = fixture(t);
  writeFileSync(join(root, 'with spaces.rs'), 'fn selected() {}\n');
  const processor = await createMarkdownProcessor({
    syntaxHighlight: false,
    remarkPlugins: [[remarkCodeImports, { root }], () => (tree) => {
      const node = tree.children[0].children[0];
      assert.equal(node.meta, 'title="shown.rs"  {1}');
    }],
  });
  const result = await processor.render('> ```rust title="shown.rs" file="with spaces.rs" {1}\n> ```');
  assert.match(result.code, /fn selected/);
});

test('ordinary code and file= text inside a title are not imports', async (t) => {
  const { render } = fixture(t);
  const result = await render('title="file=not-a-real-file.rs"', 'rust', 'fn inline() {}');
  assert.match(result.code, /fn inline/);
  assert.deepEqual(result.metadata.frontmatter[CODE_IMPORTS_KEY].files, []);
});

test('invalid line ranges fail instead of silently truncating', async (t) => {
  t.mock.method(console, 'error', () => {});
  const { render } = fixture(t);
  for (const lines of ['', '-', '0', '2-1', '1-99', '1.5', '1,2', '4-', '-4', '9007199254740992']) {
    await assert.rejects(render(`file=main.rs lines="${lines}"`), /Invalid lines=/);
  }
});

test('invalid options produce actionable failures', async (t) => {
  t.mock.method(console, 'error', () => {});
  const { render } = fixture(t);
  await assert.rejects(render('file=main.rs strip-leading-docs=false'), /does not take a value/);
  await assert.rejects(render('file="main.rs'), /requires a value/);
});

test('missing files, directories and paths outside the site fail', async (t) => {
  t.mock.method(console, 'error', () => {});
  const { render } = fixture(t);
  await assert.rejects(render('file=missing.rs'), /Cannot read code import "missing.rs"/);
  await assert.rejects(render('file=""'), /inside site/);
  await assert.rejects(render('file=../outside.rs'), /inside site/);
  await assert.rejects(render('file="/outside.rs"'), /inside site/);
  await assert.rejects(render('file="."'), /Cannot read code import/);
});

test('imported text is escaped and placeholders still run after the import', async (t) => {
  const { render } = fixture(t, '<script>{{version}}</script>\n');
  const result = await render('file=main.rs', 'html');
  assert.match(result.code, /(?:&lt;|&#x3c;)script>1\.2\.3(?:&lt;|&#x3c;)\/script>/i);
  assert.doesNotMatch(result.code, /<script>/);
});

test('source files are reread on each render', async (t) => {
  const { root, render } = fixture(t, 'fn before() {}\n');
  assert.match((await render()).code, /fn before/);
  writeFileSync(join(root, 'main.rs'), 'fn after() {}\n');
  assert.match((await render()).code, /fn after/);
});

function storeWith(entry) {
  const entries = new Map([[entry.id, entry]]);
  return {
    get: (id) => entries.get(id),
    set: (value) => {
      if (entries.get(value.id)?.digest === value.digest) return false;
      entries.set(value.id, value);
      return true;
    },
    delete: (id) => entries.delete(id),
    values: () => [...entries.values()],
  };
}

async function cachedArticle(t) {
  const f = fixture(t);
  const rendered = await f.render();
  const entry = {
    id: 'example', filePath: 'article.md', digest: 'unchanged-markdown',
    body: '```rust file="main.rs"\n```', rendered: { metadata: rendered.metadata },
  };
  writeFileSync(join(f.root, 'article.md'), entry.body);
  return { ...f, entry, store: storeWith(entry) };
}

test('a source edit invalidates cached HTML without changing the Markdown digest', async (t) => {
  const { root, entry, store } = await cachedArticle(t);
  let wrapped;
  const loader = withCodeImports({ name: 'test', async load(ctx) { wrapped = ctx.store; } }, { root });
  await loader.load({ store });
  assert.equal(wrapped.get(entry.id), entry);
  writeFileSync(join(root, 'main.rs'), 'fn edited() {}\n');
  assert.equal(wrapped.get(entry.id).digest, undefined);
  assert.equal(store.get(entry.id).digest, 'unchanged-markdown');
  rmSync(join(root, 'main.rs'));
  assert.equal(wrapped.get(entry.id).digest, undefined);
});

test('old empty imports without dependency metadata are rendered again', async (t) => {
  const { root, entry, store } = await cachedArticle(t);
  delete entry.rendered.metadata.frontmatter[CODE_IMPORTS_KEY];
  let observed;
  await withCodeImports({ name: 'test', async load(ctx) { observed = ctx.store.get(entry.id); } }, { root })
    .load({ store });
  assert.equal(observed.digest, undefined);
});

test('source-only changes also update a store that ignores equal digests', async (t) => {
  const { root, render, entry, store } = await cachedArticle(t);
  let wrapped;
  await withCodeImports({ name: 'test', async load(ctx) { wrapped = ctx.store; } }, { root }).load({ store });
  writeFileSync(join(root, 'main.rs'), 'fn edited() {}\n');
  const rendered = await render();
  assert.equal(wrapped.set({ ...entry, rendered: { html: rendered.code, metadata: rendered.metadata } }), true);
  assert.match(store.get(entry.id).rendered.html, /fn edited/);
  assert.notEqual(store.get(entry.id).digest, entry.digest);
  assert.equal(wrapped.get(entry.id).digest, entry.digest);
});

test('dev changes notify dependent articles without writing to them', async (t) => {
  const { root, entry, store } = await cachedArticle(t);
  const watcher = new EventEmitter();
  const watched = new Set();
  watcher.add = (paths) => paths.forEach((path) => watched.add(path));
  const changes = [];
  watcher.on('change', (path) => changes.push(path));
  let wrapped;
  const loader = withCodeImports({ name: 'test', async load(ctx) { wrapped = ctx.store; } }, { root });
  await loader.load({ store, watcher });
  assert.ok(watched.has(join(root, 'main.rs')));
  for (const event of ['add', 'change', 'unlink']) watcher.emit(event, join(root, 'main.rs'));
  assert.equal(changes.filter((path) => path === join(root, 'article.md')).length, 3);
  assert.equal(readFileSync(join(root, 'article.md'), 'utf8'), entry.body);
  wrapped.set({ ...entry, rendered: { metadata: { frontmatter: {
    [CODE_IMPORTS_KEY]: { version: 1, files: [] },
  } } } });
  changes.length = 0;
  watcher.emit('change', join(root, 'main.rs'));
  assert.deepEqual(changes, [join(root, 'main.rs')]);
  await loader.load({ store, watcher });
});

test('dependency hashes use the actual contents, not timestamps', async (t) => {
  const source = 'fn main() {}\n';
  const { render } = fixture(t, source);
  const hash = (await render()).metadata.frontmatter[CODE_IMPORTS_KEY].files[0].hash;
  assert.equal(hash, createHash('sha256').update(source).digest('hex'));
});
