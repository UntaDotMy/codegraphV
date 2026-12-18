# codegraphV documentation site content

This directory holds documentation-site content for codegraphV, the Rust
rewrite of the original CodeGraph project. The canonical documentation is
the repository [README](../README.md): current release v0.0.16
(14 December 2026), x64 release archives for Windows, macOS (Intel) and
Linux, one native executable with no Node.js, no npm and no telemetry.

The site configuration and landing page carry the codegraphV identity
(https://untadotmy.github.io/codegraphV/). The site is not currently
published from this repository: GitHub Pages is not enabled for it, and
the deploy workflow is manual-only (workflow_dispatch) so merging site
changes never triggers a deploy. To publish, enable Pages deliberately
(Settings > Pages > Source: GitHub Actions), run the deploy workflow, and
only then link the site as the published codegraphV documentation.

Retrieval accuracy is below the project's 1.0 gate (FAIL; latest measured
recall 0.7262, precision 0.7993, completeness 0.7632, exact pass
872/1170). No page here claims perfect or 1.0 accuracy.

Identity: the approved V-trace logo (two edges, three nodes, copper
diamond node) is canonical in `../assets/logo/`; `public/` carries only
the favicon, 16px favicon and app-icon copies a static site must serve
from its own root, PNG icons rendered from the app icon
(`apple-touch-icon.png` 180 by 180, `icon-192.png`, `icon-512.png`),
plus `site.webmanifest`. The header and footer mark
is the same geometry drawn from brand tokens in `src/styles/tokens.css`,
whose brand palette matches the logo. Facts and
metrics live in `src/lib/site-facts.ts`, and shared components in
`src/components/` (LogoMark, StatusNote, InstallBar, GraphTrace,
AccuracyMeter, AccuracyFacts, ComparisonChart, FeatureRow). Docs pages
render accuracy
through AccuracyFacts from site-facts; this README cannot import it, so
`npm run check` verifies its numbers still equal that single source.
The same checker verifies small-text contrast pairs (WCAG 4.5:1;
measured minimum 5.10:1 in light and 6.09:1 in dark), GraphTrace node
gaps and its edge ledger (including the index.astro to site-facts.ts
edge shown in the SVG, ledger and aria-label), and hex literals:
components use tokens, with
written brand exceptions only where CSS variables cannot be read
(static brand assets in `public/`, Expressive Code colours in
`astro.config.mjs`, and the meta theme-color mirror in site-facts),
each checked against the token values. Fonts are Space Grotesk and
JetBrains Mono via Fontsource (OFL-1.1), with system fallbacks.
