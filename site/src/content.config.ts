import { defineCollection } from 'astro:content';
import { docsLoader } from '@astrojs/starlight/loaders';
import { docsSchema } from '@astrojs/starlight/schema';
import { withCodeImports } from '../plugins/remark-code-imports.mjs';

export const collections = {
  docs: defineCollection({ loader: withCodeImports(docsLoader()), schema: docsSchema() }),
};
