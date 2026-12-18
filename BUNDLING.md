# Distribution

Status: current
Owner role: Documentation
Review date: 18 December 2026

codegraphV ships as one native Rust executable per platform. There is no
bundled Node.js runtime, no npm package and no JavaScript library API in a
codegraphV release.

## Release archives

Each GitHub Release carries one archive per supported platform plus a
`SHA256SUMS` file:

| Platform | Archive |
|---|---|
| Windows x64 | `codegraphV-vX.Y.Z-windows-x64.zip` |
| macOS x64 (Intel) | `codegraphV-vX.Y.Z-macos-x64.tar.gz` |
| Linux x64 | `codegraphV-vX.Y.Z-linux-x64.tar.gz` |

There are no Apple Silicon (macOS arm64), Linux arm64 or Windows arm64
release archives yet. On those platforms, build from source:

```bash
cargo build --release -p codegraph-cli
```

## Install channels

- Windows: `install-rust.ps1` from the repository root.
- macOS and Linux: `install-rust.sh` from the repository root.
- `codegraphV upgrade` re-runs the installer for a newer or named release;
  `codegraphV upgrade --rollback` restores the previous binary the
  installer kept as `codegraphV.prev`.

Both install scripts download the release archive, check it against the
release `SHA256SUMS`, stage the replacement before switching executables
and delete their temporary files. See the README for install locations,
`CODEGRAPHV_VERSION` pinning and uninstall.

## Inherited material

The original project's bundled-runtime distribution is described in the
upstream reference material under `docs/`; it does not describe how
codegraphV is distributed.
