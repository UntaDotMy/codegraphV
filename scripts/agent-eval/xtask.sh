# Sourced by the agent-eval runners: builds this repository's xtask once and sets XTASK to the
# binary, by absolute path. The `cargo xtask` alias works only inside the repository, and the
# runners change directory; a failed build or a missing binary stops the runner instead of
# leaving every report empty. Needs cargo; the first use builds xtask in release.
_xtask_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cargo build --locked --release -q --manifest-path "$_xtask_root/Cargo.toml" -p xtask \
  || { echo "agent-eval: building xtask failed" >&2; exit 1; }
# Cargo's own answer, so CARGO_TARGET_DIR and a configured target-dir, relative or not, resolve.
_xtask_target="$(cargo metadata --no-deps --format-version 1 --manifest-path "$_xtask_root/Cargo.toml" \
  | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p' | sed 's#\\\\#/#g')"
XTASK="$_xtask_target/release/xtask"
[ -x "$XTASK" ] || { echo "agent-eval: no xtask binary at $XTASK" >&2; exit 1; }
