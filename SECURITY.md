# Security policy

Status: current
Owner role: Documentation
Review date: 18 December 2026

## Supported versions

| Version | Supported |
|---|---|
| Latest release (currently v0.0.16) | Yes |
| Older releases | No; upgrade to the latest release first |

Security fixes are delivered in a new release. There is no long-term-support
branch.

## Reporting a vulnerability

Do not post exploit details, credentials, private source code or a working
proof of concept in a public issue.

Private vulnerability reporting is not yet enabled for this repository, so
there is currently no private reporting channel to link here. Until it is
enabled, open a public issue that contains only the affected version,
platform and component and a request for a private contact route, with no
technical details that would let another reader reproduce the problem.
Enabling private vulnerability reporting is a repository-settings change
that remains outstanding; this file must be updated with the private link
when that setting is turned on.

## Scope

Reports are in scope for the Rust executable and its install, upgrade,
rollback, migration, MCP server, daemon, prompt-hook and search-guard
behaviour, including index parsing of untrusted source trees and agent
configuration files written by the installer.

The TypeScript implementation retained in the repository as a parity
reference, the inherited upstream documentation and the telemetry and viewer
material retained for provenance are not shipped in the Rust release
archives. A problem that exists only there should still be reported, but it
will be classified separately from a vulnerability in the released binary.

## Security properties and limitations

- codegraphV runs locally and sends no usage telemetry.
- The MCP server checks GitHub for a newer release at most once a day;
  `CODEGRAPHV_NO_UPDATE_CHECK=1` or `DO_NOT_TRACK=1` turns that check off.
  Downloading a release happens only on an explicit `codegraphV upgrade`
  or with the opt-in `CODEGRAPHV_AUTO_UPGRADE=1`.
- Release archives are checked against the release `SHA256SUMS` by the
  install scripts before the binary is activated.
- Retrieval accuracy is below the project's 1.0 gate (latest measured
  recall 0.7218, precision 0.8006, completeness 0.7632). Treat answers as
  navigation aids, not as proof that no other call site, edge or affected
  file exists, especially for security-sensitive review.
