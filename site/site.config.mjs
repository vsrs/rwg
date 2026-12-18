export const siteOrigin = 'https://rwg.rs';

// Single source for values used across the docs pages.
// Pages reference them as {{rwgVersion}} / {{contactEmail}} placeholders,
// substituted at build time (see plugins/remark-placeholders.mjs).
export const siteConfig = {
  rwgVersion: '0.1.0',
  contactEmail: 'vit@conrlab.com',
};
