# Native Git hook policy

The Git hook helpers in `src/git_hooks.rs` back one explicit CLI opt-in:
`codegraphV init --git-hooks` installs the post-commit, post-merge and
post-checkout sync hooks, and `codegraphV uninit` removes the managed hook
blocks. Plain `init`, `install`, `index` and upgrade do not install Git
hooks, and existing non-shell user hooks are kept unchanged and reported.
Use the native watcher or explicit `codegraphV sync` for automatic-session
or manual synchronization respectively.

Calling the library helpers directly is an explicit embedding decision.
Their tests cover managed blocks, sibling hooks, worktrees and custom hook
paths.
