| repo | arm | queries | recall | located | wall ms (med) | cpu ms (med) | peak RSS MB | tokens (med) |
|---|---|---|---|---|---|---|---|---|
| serde_json | rust | 11 | 1.00 | 1.00 | 50 | 47 | 14 | 795 |
| serde_json | rg | 3 | 1.00 | 1.00 | 113 | 156 | 8 | 28501 |
| tokio | rust | 11 | 0.95 | 0.95 | 61 | 47 | 17 | 1932 |
| tokio | rg | 2 | 0.00 | 0.00 | 359 | 1523 | 8 | 105887 |
| codegraph | rust | 12 | 1.00 | 1.00 | 70 | 47 | 32 | 2931 |
| codegraph | rg | 0 | - | - | - | - | - | - |

| repo | engine | files | nodes | edges | index wall ms | index cpu ms | avg cores | peak RSS MB | peak commit MB |
|---|---|---|---|---|---|---|---|---|---|
| serde_json | rust | 69 | 2100 | 6373 | 1315 | 1938 | 1.47 | 65 | 153 |
| tokio | rust | 555 | 10537 | 31251 | 6374 | 10812 | 1.70 | 173 | 336 |
| codegraph | rust | 1878 | 52331 | 192959 | 43052 | 124703 | 2.90 | 1416 | 1590 |
