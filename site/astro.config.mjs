// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';

/* Project page on GitHub Pages: https://untadotmy.github.io/codegraphV/
   `site` + `base` make every internal link resolve under the base prefix. */
const base = '/codegraphV';
export default defineConfig({
	site: 'https://untadotmy.github.io',
	base,
	integrations: [
		starlight({
			title: 'codegraphV',
			description:
				'Trace code, query the map: one native Rust binary maps symbols and edges for coding agents.',
			favicon: '/favicon.svg',
			head: [
				{
					tag: 'link',
					attrs: { rel: 'icon', href: `${base}/favicon-16.svg`, type: 'image/svg+xml', sizes: '16x16' },
				},
				{ tag: 'link', attrs: { rel: 'manifest', href: `${base}/site.webmanifest` } },
				{ tag: 'link', attrs: { rel: 'apple-touch-icon', href: `${base}/apple-touch-icon.png` } },
			],
			social: [
				{
					icon: 'github',
					label: 'GitHub',
					href: 'https://github.com/UntaDotMy/codegraphV',
				},
			],
			customCss: [
				'@fontsource-variable/space-grotesk',
				'@fontsource-variable/jetbrains-mono',
				'./src/styles/tokens.css',
			],
			components: {
				SiteTitle: './src/components/SiteTitle.astro',
				SocialIcons: './src/components/SocialIcons.astro',
			},
			expressiveCode: {
				themes: ['github-dark'],
				styleOverrides: {
					borderRadius: '2px',
					borderColor: '#21414a',
					codeBackground: '#10201f',
					codeFontFamily: "'JetBrains Mono Variable', ui-monospace, monospace",
				},
			},
			sidebar: [
				{
					label: 'Getting Started',
					items: [
						{ label: 'Introduction', slug: 'getting-started/introduction' },
						{ label: 'Quickstart', slug: 'getting-started/quickstart' },
						{ label: 'Installation', slug: 'getting-started/installation' },
						{ label: 'Configuration', slug: 'getting-started/configuration' },
						{ label: 'Your First Graph', slug: 'getting-started/your-first-graph' },
						{ label: 'Next Steps', slug: 'getting-started/next-steps' },
					],
				},
				{
					label: 'Core Concepts',
					items: [
						{ label: 'How It Works', slug: 'core-concepts/how-it-works' },
						{ label: 'The Knowledge Graph', slug: 'core-concepts/knowledge-graph' },
						{ label: 'Resolution & Frameworks', slug: 'core-concepts/resolution' },
					],
				},
				{
					label: 'Guides',
					items: [
						{ label: 'Indexing a Project', slug: 'guides/indexing' },
						{ label: 'No Browser Viewer', slug: 'guides/viewer' },
						{ label: 'Framework Routes', slug: 'guides/framework-routes' },
						{ label: 'Affected Tests in CI', slug: 'guides/affected-tests' },
					],
				},
				{
					label: 'Reference',
					items: [
						{ label: 'MCP Server', slug: 'reference/mcp-server' },
						{ label: 'Integrations', slug: 'reference/integrations' },
						{ label: 'CLI', slug: 'reference/cli' },
						{ label: 'API', slug: 'reference/api' },
						{ label: 'Languages', slug: 'reference/languages' },
					],
				},
				{ label: 'Troubleshooting', slug: 'troubleshooting' },
			],
		}),
	],
});
