import { readFileSync } from 'node:fs'
import { defineConfig } from 'vitepress'

// Highlight ```hurl blocks with the extension's own grammar, so the docs look like the editor.
const hurlGrammar = JSON.parse(
  readFileSync(new URL('../../editors/vscode/syntaxes/hurl.tmLanguage.json', import.meta.url), 'utf8'),
)

// The user guide for Hurl Tools. Pages are plain Markdown, so they also read well on
// GitHub. Build with `npm run build` in docs/; the Docs workflow publishes it to
// GitHub Pages.
export default defineConfig({
  title: 'Hurl Tools',
  description: 'Test and explore HTTP APIs from plain-text .hurl files, in VS Code, Neovim and CI.',
  base: '/hurl-tools/',
  cleanUrls: true,
  lastUpdated: true,
  srcExclude: ['**/README.md', 'node_modules/**'],
  head: [['meta', { name: 'theme-color', content: '#ff0288' }]],
  markdown: {
    image: { lazyLoading: true },
    languages: [{ ...hurlGrammar, name: 'hurl' }],
    // Hurl's {{variables}} appear all over the prose. Escape them in text and inline code,
    // so Vue doesn't read them as template interpolations (code blocks are already safe).
    config(md) {
      const braces = (s: string) => s.replace(/\{\{/g, '&#123;&#123;').replace(/\}\}/g, '&#125;&#125;')
      for (const rule of ['text', 'code_inline'] as const) {
        const original = md.renderer.rules[rule]!
        md.renderer.rules[rule] = (tokens, idx, options, env, self) =>
          braces(original(tokens, idx, options, env, self))
      }
    },
  },

  themeConfig: {
    nav: [
      { text: 'Learning path', link: '/guide/learning-path' },
      { text: 'VS Code', link: '/guide/getting-started' },
      { text: 'Neovim', link: '/neovim/first-request', activeMatch: '/neovim/' },
      { text: 'Reference', link: '/reference/hurl-language', activeMatch: '/reference/' },
      { text: 'Tutorials and recipes', link: 'https://github.com/schroeder247/hurl-tools/wiki' },
      { text: 'Roadmap', link: 'https://github.com/schroeder247/hurl-tools/blob/main/ROADMAP.md' },
    ],
    sidebar: {
      '/': [
        {
          text: 'Start here',
          items: [
            { text: 'Learning path', link: '/guide/learning-path' },
            { text: 'Hurl from basic to advanced', link: '/guide/hurl-language' },
          ],
        },
        {
          text: 'VS Code',
          items: [
            { text: 'Getting started', link: '/guide/getting-started' },
            { text: 'Writing and sending requests', link: '/guide/requests' },
            { text: 'Responses, history and diffs', link: '/guide/responses' },
            { text: 'The request form', link: '/guide/request-form' },
            { text: 'Test Explorer and debugging', link: '/guide/testing' },
            { text: 'The pipeline graph', link: '/guide/graph' },
          ],
        },
        {
          text: 'Neovim',
          items: [
            { text: 'Overview', link: '/guide/neovim' },
            { text: 'Your first request', link: '/neovim/first-request' },
            { text: 'Running, moving and editing', link: '/neovim/running' },
            { text: 'Responses, filters and history', link: '/neovim/responses' },
            { text: 'Projects, profiles and secrets', link: '/neovim/projects' },
            { text: 'Debugging', link: '/neovim/debugging' },
            { text: 'Make it yours', link: '/neovim/customize' },
          ],
        },
        {
          text: 'Projects, in any editor',
          items: [
            { text: 'Workspaces, projects and profiles', link: '/guide/workspaces' },
            { text: 'Variables and secrets', link: '/guide/variables' },
            { text: 'Auth', link: '/guide/auth' },
            { text: 'API sync from OpenAPI', link: '/guide/api-sync' },
            { text: 'Schemas in the editor', link: '/guide/schemas' },
          ],
        },
        {
          text: 'Automate, in any editor',
          items: [
            { text: 'Scripts and hooks', link: '/guide/scripts' },
            { text: 'Loops, retries and skips', link: '/guide/control-flow' },
            { text: 'CLI and CI', link: '/guide/cli-ci' },
            { text: 'AI agents (MCP)', link: '/guide/agents' },
          ],
        },
        {
          text: 'Reference',
          items: [
            { text: 'Hurl language', link: '/reference/hurl-language' },
            { text: 'Snippets', link: '/reference/snippets' },
            { text: 'VS Code commands and settings', link: '/reference/extension' },
            { text: 'Neovim commands and options', link: '/neovim/reference' },
            { text: '.hurl/settings.json', link: '/reference/settings-json' },
            { text: 'Defaults, and why', link: '/reference/defaults' },
            { text: 'The .hurl/ folder', link: '/reference/project-files' },
            { text: 'Hurl support', link: '/reference/hurl-support' },
            { text: 'Security and enterprise', link: '/guide/security' },
            { text: 'Troubleshooting', link: '/guide/troubleshooting' },
          ],
        },
        {
          text: 'Design notes',
          collapsed: true,
          items: [
            { text: 'How data flows', link: '/DATA-FLOW' },
            { text: 'Control flow and tracing', link: '/CONTROL-FLOW' },
            { text: 'Auth reference', link: '/AUTH' },
          ],
        },
      ],
    },
    socialLinks: [{ icon: 'github', link: 'https://github.com/schroeder247/hurl-tools' }],
    editLink: {
      pattern: 'https://github.com/schroeder247/hurl-tools/edit/main/docs/:path',
      text: 'Edit this page on GitHub',
    },
    search: { provider: 'local' },
    outline: { level: [2, 3] },
    footer: {
      message:
        'Apache-2.0. An independent community project, not affiliated with Orange or the Hurl project.',
    },
  },
})
