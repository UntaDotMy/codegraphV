# Telemetry and network behaviour

Status: current
Owner role: Documentation
Review date: 18 December 2026

codegraphV collects no usage telemetry. There is no telemetry code in the
Rust binary, no machine identity is minted, and no usage payload is sent
anywhere. There is no `codegraphV telemetry` command because there is
nothing to turn off.

## Network requests

The only network behaviour in a release is release management:

- While an MCP session runs, the server checks GitHub at most once a day
  for a newer release and tells the agent when one exists. It sends no
  usage data with that check.
- `CODEGRAPHV_NO_UPDATE_CHECK=1` turns the check off; `DO_NOT_TRACK=1`
  also turns it off.
- A release archive is downloaded only on an explicit
  `codegraphV upgrade`, when an install script is run, or with the opt-in
  `CODEGRAPHV_AUTO_UPGRADE=1` seamless auto-upgrade. Downloads are checked
  against the release `SHA256SUMS`.

Indexing, CLI queries and MCP answers are computed locally from the
per-project `.codegraphV/` index.

## Inherited material

The original project had opt-out anonymous usage statistics, and its
telemetry documentation and worker code are retained in this repository
for provenance. That behaviour was removed in the Rust rewrite and does
not apply to codegraphV releases.
