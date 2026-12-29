import { copyFile, rename } from 'node:fs/promises';
import { unified } from '@astrojs/markdown-remark';
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import { siteConfig, siteOrigin } from './site.config.mjs';
import { remarkPlaceholders } from './plugins/remark-placeholders.mjs';
import { remarkCodeImports } from './plugins/remark-code-imports.mjs';

// rwg.rs - the rwg documentation site: a learning track plus a reference.
// Section numbers live in the sidebar labels, not in the URLs.
export default defineConfig({
  site: siteOrigin,
  output: 'static',
  trailingSlash: 'always',
  build: { format: 'directory' },
  markdown: {
    processor: unified({
      remarkPlugins: [remarkCodeImports, [remarkPlaceholders, siteConfig]],
    }),
  },
  integrations: [
    starlight({
      title: 'rwg',
      disable404Route: true,
      description:
        'Learn rwg: desktop interfaces with HTML, CSS, and JavaScript, powered by Rust.',
      favicon: '/favicon.svg',
      head: [
        { tag: 'link', attrs: { rel: 'sitemap', href: '/sitemap.xml' } },
        {
          tag: 'script',
          attrs: {
            type: 'module',
            src: 'https://static.cloudflareinsights.com/beacon.min.js',
            'data-cf-beacon': '{"token": "fa8c50d4b0c94649ad8de9c361cbb6e0"}',
          },
        },
      ],
      social: [
        { icon: 'github', label: 'rwg on GitHub', href: 'https://github.com/vsrs/rwg' },
      ],
      customCss: ['./src/styles/custom.css'],
      components: { Hero: './src/components/HomeHero.astro' },
      defaultLocale: 'root',
      locales: { root: { label: 'English', lang: 'en' } },
      expressiveCode: { themes: ['github-dark', 'github-light'] },
      sidebar: [
        {
          label: '1. Getting started',
          items: [
            { label: '1.1 What is rwg?', slug: 'getting-started/what-is-rwg' },
            { label: '1.2 Installation', slug: 'getting-started/installation' },
            { label: '1.3 Your first window', slug: 'getting-started/first-window' },
            { label: '1.4 Anatomy of a project', slug: 'getting-started/project-structure' },
            { label: '1.5 Platform support', slug: 'getting-started/platforms' },
          ],
        },
        {
          label: '2. Core concepts',
          items: [
            { label: '2.1 Documents and the host', slug: 'concepts/documents-and-host' },
            { label: '2.2 The frame', slug: 'concepts/the-frame' },
            { label: '2.3 The layout model', slug: 'concepts/layout' },
            { label: '2.4 Styling and the cascade', slug: 'concepts/styling' },
            { label: '2.5 Events and behaviors', slug: 'concepts/events-and-behaviors' },
            { label: '2.6 Keyboard and IME', slug: 'concepts/keyboard-and-ime' },
            { label: '2.7 Scripting', slug: 'concepts/scripting' },
            { label: '2.8 The Rust bridge', slug: 'concepts/rust-bridge' },
          ],
        },
        {
          label: '3. Examples',
          items: [
            { label: '3.1 Runnable examples', slug: 'examples' },
            { label: '3.2 Sample gallery', slug: 'samples' },
            { label: '3.3 Desktop GUI comparison', slug: 'desktop-comparison' },
          ],
        },
        {
          label: '4. HTML',
          items: [
            { label: '4.1 Elements', slug: 'html/elements' },
            { label: '4.2 Forms and controls', slug: 'html/forms' },
            { label: '4.3 Dialogs', slug: 'html/dialogs' },
            { label: '4.4 Popups, menus, and tooltips', slug: 'html/popups' },
            { label: '4.5 Frameset and splitter', slug: 'html/frameset' },
            { label: '4.6 Window title and chrome', slug: 'html/window-chrome' },
            { label: '4.7 Entities', slug: 'html/entities' },
          ],
        },
        {
          label: '5. CSS',
          items: [
            { label: '5.1 How styles apply', slug: 'css/applying' },
            { label: '5.2 Selectors', slug: 'css/selectors' },
            { label: '5.3 Values and units', slug: 'css/values' },
            { label: '5.4 At-rules and nesting', slug: 'css/at-rules' },
            { label: '5.5 Layout properties', slug: 'css/layout-properties' },
            { label: '5.6 Visual properties', slug: 'css/visual-properties' },
            { label: '5.7 Text and fonts', slug: 'css/text' },
            { label: '5.8 Interaction and scrolling', slug: 'css/interaction' },
            { label: '5.9 Motion', slug: 'css/motion' },
            { label: '5.10 UA styles and compatibility', slug: 'css/compatibility' },
          ],
        },
        {
          label: '6. Script',
          items: [
            { label: '6.1 DOM API', slug: 'script/dom-api' },
            { label: '6.2 Events', slug: 'script/events' },
            { label: '6.3 JSX', slug: 'script/jsx' },
            {
              label: '6.4 Components',
              items: [
                { label: '6.4.1 Overview', slug: 'script/components' },
                { label: '6.4.2 Lifecycle', slug: 'script/components/lifecycle' },
                { label: '6.4.3 Inputs and state', slug: 'script/components/updates' },
                { label: '6.4.4 Styling', slug: 'script/components/styling' },
              ],
            },
            { label: '6.5 ES modules', slug: 'script/modules' },
            { label: '6.6 Precompiled JavaScript', slug: 'script/bytecode' },
          ],
        },
        {
          label: '7. Native',
          items: [
            { label: '7.1 Application and windows', slug: 'native/application' },
            { label: '7.2 Lifecycle', slug: 'native/lifecycle' },
            { label: '7.3 Resources', slug: 'native/resources' },
            { label: '7.4 Background work', slug: 'native/background-work' },
            { label: '7.5 Custom behaviors', slug: 'native/controls' },
            { label: '7.6 Virtual parts', slug: 'native/virtual-parts' },
            { label: '7.7 Drag and drop', slug: 'native/drag-and-drop' },
            { label: '7.8 Log view', slug: 'native/log-view' },
          ],
        },
        {
          label: '8. Guides',
          items: [
            { label: '8.1 External assets', slug: 'guides/external-assets' },
            { label: '8.2 Debugging', slug: 'guides/debugging' },
            { label: '8.3 Testing UI', slug: 'guides/testing-ui' },
            { label: '8.4 Accessibility', slug: 'guides/accessibility' },
            { label: '8.5 Images', slug: 'guides/images' },
            { label: '8.6 Themes and dark mode', slug: 'guides/themes' },
            { label: '8.7 Flexbox layout', slug: 'guides/flexbox' },
            { label: '8.8 Grid layout', slug: 'guides/grid' },
            { label: '8.9 Build a resizable desktop layout', slug: 'guides/desktop-layout' },
            { label: '8.10 Media and container queries', slug: 'guides/responsive' },
            { label: '8.11 Scrolling and scrollbars', slug: 'guides/scrolling' },
            { label: '8.12 Right-to-left text and layout', slug: 'guides/rtl' },
            { label: '8.13 Carets and selections', slug: 'guides/carets-and-selections' },
            { label: '8.14 Multiline text editor', slug: 'guides/text-editor' },
            { label: '8.15 Add motion to an interface', slug: 'guides/animation' },
            { label: '8.16 Native CSS functions', slug: 'guides/css-functions' },
            { label: '8.17 Frame pacing', slug: 'guides/frame-pacing' },
            { label: '8.18 Select controls', slug: 'guides/select' },
            { label: '8.19 Split buttons', slug: 'guides/split-button' },
            { label: '8.20 Tooltips', slug: 'guides/tooltips' },
            { label: '8.21 Typography', slug: 'guides/typography' },
            { label: '8.22 Toggle switches', slug: 'native/toggle-switch' },
            { label: '8.23 Tables and virtual rows', slug: 'guides/tables' },
            { label: '8.24 Trees and lazy loading', slug: 'guides/trees' },
          ],
        },
        { label: 'Rust API', link: '/api/rwg/' },
        { label: 'Licensing', slug: 'licensing' },
      ],
    }),
    {
      name: 'rwg-docs-sitemap',
      hooks: {
        // Starlight writes one URL set plus an index. Keep both old URLs
        // working and expose the URL set directly at /sitemap.xml.
        'astro:build:done': async ({ dir }) => {
          // GitHub Pages serves the custom error page from the site root.
          await rename(new URL('404/index.html', dir), new URL('404.html', dir));
          await copyFile(new URL('sitemap-0.xml', dir), new URL('sitemap.xml', dir));
        },
      },
    },
  ],
});
