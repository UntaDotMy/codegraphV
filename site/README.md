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

Retrieval accuracy is below the project's 1.0 gate (latest measured recall
0.7218, precision 0.8006, completeness 0.7632). No page here claims perfect
or 1.0 accuracy.
