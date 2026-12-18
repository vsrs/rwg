import assert from 'node:assert/strict';
import test from 'node:test';
import { checkSitemap, pageUrl, redirectUrl, sitemapXml } from './canonical.mjs';

test('directory indexes use trailing slashes and rustdoc items keep their filenames', () => {
  assert.equal(pageUrl('index.html'), 'https://rwg.rs/');
  assert.equal(pageUrl('script/components/index.html'), 'https://rwg.rs/script/components/');
  assert.equal(pageUrl('api/rwg/index.html'), 'https://rwg.rs/api/rwg/');
  assert.equal(pageUrl('api/rwg/fn.index.html'), 'https://rwg.rs/api/rwg/fn.index.html');
});

test('redirects resolve relative to the rustdoc page and normalize module indexes', () => {
  const url = pageUrl('api/rwg/old/index.html');
  assert.equal(redirectUrl('<title>rwg</title>', url), undefined);
  assert.equal(redirectUrl('<meta http-equiv="refresh" content="0;URL=../index.html">', url),
    'https://rwg.rs/api/rwg/');
  assert.equal(redirectUrl('<meta http-equiv="refresh" content="0; url=../struct.Item.html">', url),
    'https://rwg.rs/api/rwg/struct.Item.html');
  assert.throws(() => redirectUrl('<meta http-equiv="refresh" content="5">', url));
});

test('a sitemap must list each canonical page exactly once', () => {
  const home = pageUrl('index.html');
  const doc = pageUrl('script/components/index.html');
  const pages = new Set([doc, home]);
  checkSitemap('docs', sitemapXml(pages), pages);
  assert.throws(() => checkSitemap('docs', sitemapXml([home]), pages), /missing/);
  assert.throws(() => checkSitemap('docs', sitemapXml([home, home]), pages), /duplicate/);
  assert.throws(() => checkSitemap('docs', sitemapXml([...pages, pageUrl('api/')]), pages), /unexpected/);
});
