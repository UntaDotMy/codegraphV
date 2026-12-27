# The compiler warnings of the vendored grammars

`crates/codegraph-extract/build.rs` compiles the C in `crates/codegraph-extract/grammars/` with every
warning on, and hides none. Upstream's scanners have some, so `compiler-warnings.patch` removes their
causes. It comes last: after a grammar's own patch, where it has one. No tree changes.

| In | Warning | What the patch does |
|---|---|---|
| dart, javascript, nix, swift, tsx, typescript | a scanner function that takes a parameter only because tree-sitter passes it | says so: `(void)payload;` |
| dart, scala | a function nothing calls | removes it |
| ruby, scala | `array_pop` used as a statement drops its value | says so: `(void)array_pop(…)` |
| objc | the lexer macro sets `eof`, which this grammar never reads | says so: `(void)eof;` |
| swift | GCC cannot tell that a result is set whenever it is read | sets it from the start |

CI compiles them with `CODEGRAPHV_DENY_WARNINGS=1`, which makes a warning an error, with GCC on
Linux and with Microsoft's compiler on Windows.

The logs of CI are to hold no other warnings either. Every workflow names the first branch of a new
repository (`GIT_CONFIG_COUNT`, `init.defaultBranch`), about which `git init` warns in each checkout
otherwise, and the site is deployed through GitHub's REST interface: `actions/deploy-pages` uses a
module that Node has deprecated, and Node says so.

## Rebuild

From the root of this repository, with the grammar's files as its own document says:

```text
git apply --directory=crates/codegraph-extract/grammars docs/grammars/compiler-warnings.patch
```

`git apply --include='swift/*' …` takes one grammar's part.

| file | sha256 as vendored |
|---|---|
| `dart/scanner.c` | `895beb3cad5b7cbee0342fdd308d922cea0e735b666cf516713ffca28ace2297` |
| `javascript/scanner.c` | `ce23fed60b89b042e1f25cf086ba913fdf3b74b7b406e6da485bded5d853694e` |
| `nix/scanner.c` | `0891049709b6c3ad4630172f9e953df8f4c9777599a4267aaa246ccccda301f2` |
| `objc/tree_sitter/parser.h` | `e7c0c7bbc9a52e815eaff1596f291d779db5afe666ac0354fe99fbf23feff6db` |
| `ruby/scanner.c` | `c1b90ab617d87231675dbe7055d2eb96fb877fc8ceaacd361deea1329939ac4b` |
| `scala/scanner.c` | `545fd920a2d0044fbefe7ec07833f669c2b7aebffb20e317220cf5920650b234` |
| `swift/scanner.c` | `c75e5045cf2c23bb85c8aecab8ecba485ef5bbea7be8a9eb3124cf3c1c787a66` |
| `tsx/scanner.c` | `695599d660462e3e6c29e2208a77d708d02f7eaa60fa49fa9163d37c4b777880` |
| `typescript/scanner.c` | `3f7e0e14141d91dc5aa4e9b45836daa1fe031594347d9713501d83c9a16de4a9` |
| `typescript/scanner.h` | `31a9c7b644848144242ad2a23ba3fc051c165630c6d5a792fbc8b409f9ea8ed3` |

sha256 of the files with LF line endings, as git stores them.
