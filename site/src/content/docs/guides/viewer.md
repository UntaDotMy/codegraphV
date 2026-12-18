---
title: Browser Viewer
description: codegraphV does not ship a browser viewer.
---

codegraphV has **no browser viewer** and no `codegraphV ui` command. The
viewer described in the original project's documentation is not part of a
codegraphV release, and the viewer material retained in this repository is
upstream-reference and historical material only.

To read the graph, use the MCP tools from an agent session
(`codegraphV_explore` first) or the CLI:

```bash
codegraphV explore "<symbols or question>"
codegraphV node <symbol>
codegraphV callers <symbol>
codegraphV callees <symbol>
codegraphV impact <symbol>
```
