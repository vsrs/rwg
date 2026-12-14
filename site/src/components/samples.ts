// The documentation's samples (`site/samples/<group>/<name>.html`): each a
// small page whose picture examples/capture draws.
const samples = import.meta.glob('../../samples/*/*.html', {
  eager: true,
  query: '?raw',
  import: 'default',
}) as Record<string, string>;

export const sampleNames = Object.keys(samples)
  .map(path => path.slice('../../samples/'.length, -'.html'.length))
  .sort();

/** `group/name`'s markup as a reader copies it: without the `<!-- shot -->`
 * comment that tells the capture tool how to take its picture. */
export function sampleMarkup(name: string): string {
  const raw = samples[`../../samples/${name}.html`];
  if (typeof raw !== 'string') throw new Error(`Missing sample: samples/${name}.html`);
  return raw.replace(/^\s*<!--\s*shot[\s\S]*?-->\s*/, '').trim();
}

/** The part of a sample between `start` and `end` (both included or, with
 * no `end`, to the end): a style block, a script. */
export function sampleExcerpt(name: string, start: string, end?: string): string {
  const all = sampleMarkup(name);
  const a = all.indexOf(start);
  if (a < 0) throw new Error(`samples/${name}.html has no ${start}`);
  const b = end ? all.indexOf(end, a) : -1;
  return (b < 0 ? all.slice(a) : all.slice(a, b + end!.length)).trim();
}
