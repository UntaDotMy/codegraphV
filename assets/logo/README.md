# codegraphV logo

The mark is a V trace: two edges, three nodes, and a copper diamond node
where the trace lands. This directory is the canonical source for every
variant. The documentation site serves copies of `favicon.svg`,
`favicon-16.svg` and `app-icon.svg` from `site/public/`, because a static
site must serve those files from its own root, plus PNG icons rendered
from `app-icon.svg` (`apple-touch-icon.png` at 180 by 180, and
`icon-192.png` / `icon-512.png` for the web app manifest). Do not edit
the copies without updating the files here in the same change.

| File | Use |
|---|---|
| `mark.svg` | Mark on light backgrounds (transparent) |
| `mark-dark.svg` | Mark on dark backgrounds (transparent) |
| `mark-mono.svg` | Single-colour mark on light backgrounds |
| `mark-mono-white.svg` | Single-colour mark on dark backgrounds |
| `lockup-light.svg` | Mark and wordmark on light backgrounds (transparent) |
| `lockup-dark.svg` | Mark and wordmark on the dark plate |
| `lockup-dark-transparent.svg` | Mark and wordmark on dark backgrounds (transparent; README header) |
| `lockup-mono.svg` | Single-colour mark and wordmark |
| `favicon.svg` | Browser tab icon |
| `favicon-16.svg` | 16px tab icon, simplified for small sizes |
| `app-icon.svg` | Application icon, 512 by 512 |

Palette: dark `#10201F`, mint `#E7F2EC`, teal `#0E7C7B` on light and
`#2EC4B6` on dark, copper `#C96F2E`, ink `#191713` for the light wordmark
and nodes. Keep clear space of a quarter of the mark width on every side.
Minimum sizes: lockup 160px wide, mark 16px (use `favicon-16.svg` at that
size). Do not recolour, stretch, rotate, add effects, or place the light
lockup on a dark background; pick the variant made for the background.
Wordmark letterforms are outlined paths from DejaVu Sans Bold (free to use
and distribute), so the files need no font at render time.
