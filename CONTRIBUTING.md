# Contributing

Status: current
Owner role: Documentation
Review date: 23 December 2026

## Contribution process

1. Open or reference an issue describing the problem, expected behaviour, platform and evidence.
2. Keep each pull request focused on one change, with one writer per branch.
3. Add or update tests for behaviour changes and regression tests for defects.
4. Update user documentation and the changelog in the same pull request when behaviour, configuration, limitations or installation changes. Every user-facing change merged since the last release tag needs a changelog entry under `[Unreleased]`; internal checker or CI changes may share one aggregated entry, but the pull request must state that classification instead of omitting the entry silently.
5. Ensure continuous integration passes on the exact pull-request head, including sibling jobs and supported operating systems.
6. Address review findings and record unresolved limitations honestly.
7. Answer the issue: say what was found, and which pull request fixes it. Whoever reported an issue that proved right, or had a pull request merged, is added to [CONTRIBUTORS.md](CONTRIBUTORS.md) in that pull request, with the picture of the account (`https://avatars.githubusercontent.com/u/<number>`, the number is the `id` at `https://api.github.com/users/<account>`) and the new count in the badge of the README.

## Code comments, `@param` and documentation

New or changed comment blocks are at most two physical lines. Summary or
explanatory logic comments using `//` are prohibited; summaries belong in
the documentation. Every named parameter must have an exact `@param` in a
doc comment of at most two lines. An independent reviewer checks compliance
and the single operations coordinator is the final gate. Documentation and,
where applicable, the changelog are updated in the same pull request, or a
no-documentation-impact justification is recorded as a
`Doc-Impact-Approved: <reason>` line in the pull-request body and approved
by an independent reviewer; the workflow honours it only with that approved
review. The full standard is
[docs/code-comment-standard.md](docs/code-comment-standard.md), checked on
the pull-request diff by the `Code comment gate` workflow, which is
advisory at server level until a repository ruleset requires it
(`scripts/check_code_comments.py`).

## Changes to the documentation alone

A pull request that touches nothing but `docs/`, `audit/`, `release-notes/`,
`site/`, `assets/` and the documents beside the README builds and tests no
program. The `docs` job of the `Rust PR` workflow checks that links and anchors
lead somewhere (`python3 scripts/check_docs.py`) and, if their pages are
touched, that the site's lists of commands, settings and agents are the
program's own. The site is built and checked by its own workflow. One other file
is enough for the whole run.

## Documentation standard

Documentation must be professional, factual and free of personal names and casual pronouns; [CONTRIBUTORS.md](CONTRIBUTORS.md) names GitHub accounts. A limitation must not be removed until a merged fix and verification evidence exist. Version numbers in documentation must match the latest release and the workspace version; inherited upstream material must be labelled as such and must not be presented as current codegraphV behaviour. Security reporting guidance lives in [SECURITY.md](SECURITY.md).
