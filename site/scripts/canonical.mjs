import { siteOrigin } from '../site.config.mjs';

// Paths are relative to the site root with forward slashes. Rustdoc
// serves both directory indexes and files such as struct.Document.html.
export function pageUrl(path) {
  return new URL('/' + path.replace(/(^|\/)index\.html$/, '$1'), siteOrigin).href;
}

// Only rustdoc and the /api/ landing page emit meta refresh redirects.
export function redirectUrl(head, url) {
  const refresh = head.match(/<meta\b[^>]*\bhttp-equiv="refresh"[^>]*>/i);
  if (!refresh) return;
  const target = refresh[0].match(/\bcontent="0;\s*url=([^"]+)"/i)?.[1];
  if (!target) throw new Error(`Unsupported redirect on ${url}`);
  return new URL(target, url).href.replace(/\/index\.html$/, '/');
}

export function sitemapXml(urls) {
  const entries = [...urls].sort().map(url =>
    `  <url><loc>${url.replaceAll('&', '&amp;')}</loc></url>`);
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">',
    ...entries,
    '</urlset>',
    '',
  ].join('\n');
}

// Compare the URL sets from the generated HTML and XML, including duplicates.
export function checkSitemap(name, xml, pages) {
  const remaining = new Set(pages);
  for (const [, loc] of xml.matchAll(/<loc>([^<]+)<\/loc>/g)) {
    const url = loc.replaceAll('&amp;', '&');
    if (!remaining.delete(url)) throw new Error(`${name}: unexpected or duplicate URL ${url}`);
  }
  if (remaining.size) throw new Error(`${name}: missing ${remaining.values().next().value}`);
}
