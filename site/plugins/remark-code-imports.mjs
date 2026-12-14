import { createHash } from 'node:crypto';
import { readFileSync, realpathSync } from 'node:fs';
import { isAbsolute, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

export const CODE_IMPORTS_KEY = '__rwgCodeImports';
const VERSION = 1;
const BOOK_ROOT = fileURLToPath(new URL('../', import.meta.url));
const OPTIONS = new Set(['file', 'lines', 'strip-leading-docs']);

function inside(root, path) {
  const rel = relative(root, path);
  return !isAbsolute(rel) && rel !== '..' && !rel.startsWith(`..${sep}`);
}

function readSource(root, name) {
  if (!name || isAbsolute(name) || !inside(root, resolve(root, name))) {
    throw new Error(`Code import must name a file inside site/: ${name}`);
  }
  const path = resolve(root, name);
  try {
    if (!inside(realpathSync(root), realpathSync(path))) {
      throw new Error('the file resolves outside site/');
    }
    const source = readFileSync(path, 'utf8');
    return {
      path: relative(root, path).split(sep).join('/'),
      hash: createHash('sha256').update(source).digest('hex'),
      source,
    };
  } catch (error) {
    throw new Error(`Cannot read code import "${name}": ${error.message}`, { cause: error });
  }
}

function tokens(meta) {
  const out = [];
  for (let i = 0; i < meta.length;) {
    if (/\s/.test(meta[i])) { i++; continue; }
    const start = i;
    let quote;
    for (; i < meta.length; i++) {
      const ch = meta[i];
      if (quote) { if (ch === quote) quote = undefined; }
      else if (ch === '"' || ch === "'") quote = ch;
      else if (/\s/.test(ch)) break;
    }
    out.push({ raw: meta.slice(start, i), start, end: i });
  }
  return out;
}

function options(meta = '') {
  const parts = tokens(meta);
  if (!parts.some(({ raw }) => /^file(?:=|$)/.test(raw))) return;
  const values = new Map();
  let remaining = '';
  let end = 0;
  for (const part of parts) {
    const key = part.raw.split('=', 1)[0];
    if (!OPTIONS.has(key)) continue;
    if (key === 'file' || key === 'lines') {
      const match = part.raw.match(/^[\w-]+=(?:"([^"]*)"|'([^']*)'|([^\s"']+))$/);
      if (!match) throw new Error(`${key} requires a value in a code import`);
      values.set(key, match[1] ?? match[2] ?? match[3]);
    } else {
      if (part.raw !== key) throw new Error(`${key} does not take a value`);
      values.set(key, true);
    }
    remaining += meta.slice(end, part.start);
    end = part.end;
  }
  remaining += meta.slice(end);
  return { values, meta: remaining.trim() || null };
}

function excerpt(source, values) {
  const normalized = source.replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n');
  const lines = normalized ? normalized.split('\n') : [];
  if (lines.at(-1) === '') lines.pop();
  let selected = lines;
  if (values.has('lines')) {
    const range = values.get('lines');
    const match = range.match(/^([1-9]\d*)?(?:-([1-9]\d*)?)?$/);
    const start = Number(match?.[1] ?? 1);
    const end = range.includes('-') ? Number(match?.[2] ?? lines.length) : start;
    if (!match || !match[1] && !match[2]
      || !Number.isSafeInteger(start) || !Number.isSafeInteger(end) || end < start || end > lines.length) {
      throw new Error(`Invalid lines="${values.get('lines')}": use a 1-based inclusive range within ${lines.length} source lines`);
    }
    selected = lines.slice(start - 1, end);
  }
  if (values.has('strip-leading-docs')) {
    let first = 0;
    while (first < selected.length && /^\s*(?:\/\/!.*)?$/.test(selected[first])) first++;
    selected = selected.slice(first);
  }
  return selected.join('\n');
}

/** Import source files before highlighting and placeholder substitution. */
export function remarkCodeImports({ root = BOOK_ROOT } = {}) {
  root = root instanceof URL ? fileURLToPath(root) : resolve(root);
  return (tree, file) => {
    const files = new Map();
    const walk = (node) => {
      if (node.type === 'code') {
        try {
          const parsed = options(node.meta ?? '');
          if (parsed) {
            const source = readSource(root, parsed.values.get('file'));
            node.value = excerpt(source.source, parsed.values);
            node.meta = parsed.meta;
            files.set(source.path, { path: source.path, hash: source.hash });
          }
        } catch (error) {
          file.fail(error.message, node);
        }
      }
      for (const child of node.children ?? []) walk(child);
    };
    walk(tree);
    file.data.astro ??= {};
    file.data.astro.frontmatter ??= {};
    // Persist dependency hashes with Astro's rendered Markdown cache.
    file.data.astro.frontmatter[CODE_IMPORTS_KEY] = { version: VERSION, files: [...files.values()] };
  };
}

/** Keep Astro's cached articles and dev preview in sync with imported files. */
export function withCodeImports(loader, { root = BOOK_ROOT } = {}) {
  root = root instanceof URL ? fileURLToPath(root) : resolve(root);
  let cleanup;
  return {
    ...loader,
    name: `${loader.name}:code-imports`,
    async load(context) {
      cleanup?.();
      const { store, watcher } = context;
      const readers = new Map();
      const sources = new Map();
      const record = (entry) => entry?.rendered?.metadata?.frontmatter?.[CODE_IMPORTS_KEY];
      const forget = (article) => {
        for (const path of sources.get(article) ?? []) {
          const set = readers.get(path);
          set?.delete(article);
          if (!set?.size) readers.delete(path);
        }
        sources.delete(article);
      };
      const remember = (entry) => {
        if (!entry?.filePath) return;
        const article = resolve(root, entry.filePath);
        forget(article);
        const paths = new Set((record(entry)?.files ?? []).map(({ path }) => resolve(root, path)));
        if (!paths.size) return;
        sources.set(article, paths);
        for (const path of paths) {
          if (!readers.has(path)) readers.set(path, new Set());
          readers.get(path).add(article);
        }
        watcher?.add([...paths]);
      };
      const current = (entry) => {
        const imports = record(entry);
        if (!imports) return !entry?.body?.includes('file=');
        if (imports.version !== VERSION) return false;
        return imports.files.every(({ path, hash }) => {
          try { return readSource(root, path).hash === hash; }
          catch { return false; }
        });
      };
      const wrapped = new Proxy(store, {
        get(target, key) {
          if (key === 'get') return (id) => {
            const entry = target.get(id);
            if (!entry || !current(entry)) return entry ? { ...entry, digest: undefined } : entry;
            const digest = record(entry)?.markdownDigest;
            return digest === undefined ? entry : { ...entry, digest };
          };
          if (key === 'set') return (entry) => {
            const imports = record(entry);
            let stored = entry;
            if (imports?.files.length) {
              // Astro also skips store writes when the digest is unchanged.
              // Preserve the Markdown digest for the glob loader's next lookup,
              // but use source hashes too when deciding whether HTML changed.
              const digest = createHash('sha256')
                .update(JSON.stringify([entry.digest, imports.files])).digest('hex');
              stored = {
                ...entry, digest,
                rendered: {
                  ...entry.rendered,
                  metadata: {
                    ...entry.rendered.metadata,
                    frontmatter: {
                      ...entry.rendered.metadata.frontmatter,
                      [CODE_IMPORTS_KEY]: { ...imports, markdownDigest: entry.digest },
                    },
                  },
                },
              };
            }
            const result = target.set(stored);
            remember(stored);
            return result;
          };
          if (key === 'delete') return (id) => {
            const entry = target.get(id);
            if (entry?.filePath) forget(resolve(root, entry.filePath));
            return target.delete(id);
          };
          const value = Reflect.get(target, key, target);
          return typeof value === 'function' ? value.bind(target) : value;
        },
      });
      await loader.load({ ...context, store: wrapped });
      for (const entry of store.values()) remember(entry);
      if (!watcher) return;
      let notifying = false;
      const refresh = (path) => {
        if (notifying) return;
        notifying = true;
        try {
          // Reuse the loader's ordinary change path without touching the article.
          for (const article of readers.get(resolve(path)) ?? []) watcher.emit('change', article);
        } finally { notifying = false; }
      };
      for (const event of ['add', 'change', 'unlink']) watcher.on(event, refresh);
      cleanup = () => {
        for (const event of ['add', 'change', 'unlink']) watcher.off(event, refresh);
      };
    },
  };
}
