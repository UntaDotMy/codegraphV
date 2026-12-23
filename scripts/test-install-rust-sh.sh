#!/bin/sh
# Platform checks of install-rust.sh. uname, curl and wget are stubbed on PATH, and curl and wget
# always fail, so nothing is downloaded and the script's own messages are what is compared.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
installer="$here/../install-rust.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
cat > "$work/bin/uname" <<'STUB'
#!/bin/sh
case "$1" in
  -s) echo "$STUB_OS" ;;
  -m) echo "$STUB_ARCH" ;;
esac
STUB
for tool in curl wget; do
  printf '#!/bin/sh\nexit 22\n' > "$work/bin/$tool"
done
chmod +x "$work/bin/uname" "$work/bin/curl" "$work/bin/wget"

failures=0
# check <label> <os> <arch> <text the output must contain> <text the output must not contain>
check() {
  set +e
  out=$(STUB_OS="$2" STUB_ARCH="$3" PATH="$work/bin:$PATH" TMPDIR="$work" CODEGRAPHV_VERSION=v0.0.13 \
    CODEGRAPHV_INSTALL_DIR="$work/install" sh "$installer" 2>&1)
  status=$?
  set -e
  if [ "$status" -eq 1 ] && printf '%s' "$out" | grep -q -- "$4" \
    && { [ -z "$5" ] || ! printf '%s' "$out" | grep -q -- "$5"; }; then
    echo "ok   $1"
  else
    echo "FAIL $1: exit $status, output: $out"
    failures=$((failures + 1))
  fi
}

check "macOS arm64 proceeds to the download" Darwin arm64 "Could not download" "Apple Silicon"
check "Linux arm64 proceeds to the download" Linux aarch64 "Could not download" "No Linux arm64"
check "macOS x64 proceeds to the download" Darwin x86_64 "Could not download" "Apple Silicon"
check "an unsupported CPU still fails closed" Linux riscv64 "Unsupported CPU" ""

# A whole install from a local release: curl serves the files from $work/release. The marker
# beside the binary names the sha256 of the binary put in place, and no stage file is left.
mkdir -p "$work/release/codegraphV-v0.0.13-linux-x64" "$work/serve"
printf '#!/bin/sh\necho "codegraphV 0.0.13"\n' > "$work/release/codegraphV-v0.0.13-linux-x64/codegraphV"
chmod +x "$work/release/codegraphV-v0.0.13-linux-x64/codegraphV"
tar -czf "$work/release/codegraphV-v0.0.13-linux-x64.tar.gz" -C "$work/release" codegraphV-v0.0.13-linux-x64
sha() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }
printf '%s  codegraphV-v0.0.13-linux-x64.tar.gz\n' "$(sha "$work/release/codegraphV-v0.0.13-linux-x64.tar.gz")" > "$work/release/SHA256SUMS"
cp "$work/bin/uname" "$work/serve/uname"
printf '#!/bin/sh\n# curl -fsSL <url> -o <file>\ncp "$RELEASE/$(basename "$2")" "$4"\n' > "$work/serve/curl"
printf '#!/bin/sh\necho "$@" >> "$GH_LOG"\nexit "${GH_EXIT:-0}"\n' > "$work/serve/gh"
chmod +x "$work/serve/curl" "$work/serve/gh"
set +e
out=$(STUB_OS=Linux STUB_ARCH=x86_64 RELEASE="$work/release" GH_LOG="$work/gh.log" PATH="$work/serve:$PATH" TMPDIR="$work" \
  CODEGRAPHV_VERSION=v0.0.13 CODEGRAPHV_INSTALL_DIR="$work/local" sh "$installer" 2>&1)
status=$?
set -e
if [ "$status" -eq 0 ] && [ ! -e "$work/gh.log" ]; then
  echo "ok   an install asks nothing of the GitHub CLI"
else
  echo "FAIL install without the GitHub CLI: exit $status, gh ran with '$(cat "$work/gh.log" 2>/dev/null)', output: $out"
  failures=$((failures + 1))
fi
marker=$(cat "$work/local/codegraphV.sha256" 2>/dev/null || true)
left=$(ls -A "$work/local" | grep -v '^codegraphV$' | grep -v '^codegraphV.sha256$' || true)
mode=$(ls -l "$work/local/codegraphV.sha256" 2>/dev/null | cut -c1-10)
binary_mode=$(ls -l "$work/local/codegraphV" 2>/dev/null | cut -c1-10)
if [ "$status" -eq 0 ] && [ "$marker" = "$(sha "$work/local/codegraphV")" ] && [ -z "$left" ] && [ "$mode" = "-rw-r--r--" ] && [ "$binary_mode" = "-rwxr-xr-x" ]; then
  echo "ok   a local install writes the verified-install marker for the binary in place"
else
  echo "FAIL local install: exit $status, marker '$marker' ($mode), binary $binary_mode, left '$left', output: $out"
  failures=$((failures + 1))
fi

# A second install over the first keeps the previous binary and its records with
# their content: the version it reported and the marker that named it. Those records
# are what a later rollback restores and proves its state from.
set +e
out=$(STUB_OS=Linux STUB_ARCH=x86_64 RELEASE="$work/release" GH_LOG="$work/gh.log" PATH="$work/serve:$PATH" TMPDIR="$work" \
  CODEGRAPHV_VERSION=v0.0.13 CODEGRAPHV_INSTALL_DIR="$work/local" sh "$installer" 2>&1)
status=$?
set -e
prev_version=$(cat "$work/local/codegraphV.prev.version" 2>/dev/null || true)
prev_sha=$(cat "$work/local/codegraphV.prev.sha256" 2>/dev/null || true)
marker=$(cat "$work/local/codegraphV.sha256" 2>/dev/null || true)
left=$(ls -A "$work/local" | grep -v '^codegraphV$' | grep -v '^codegraphV.sha256$' \
  | grep -v '^codegraphV.prev$' | grep -v '^codegraphV.prev.version$' \
  | grep -v '^codegraphV.prev.sha256$' || true)
if [ "$status" -eq 0 ] && [ -x "$work/local/codegraphV.prev" ] \
  && [ "$prev_version" = "codegraphV 0.0.13" ] && [ "$prev_sha" = "$marker" ] \
  && [ "$prev_sha" = "$(sha "$work/local/codegraphV.prev")" ] && [ -z "$left" ]; then
  echo "ok   a second install keeps the previous binary, its version and its marker"
else
  echo "FAIL second install: exit $status, prev_version '$prev_version', prev_sha '$prev_sha', marker '$marker', left '$left', output: $out"
  failures=$((failures + 1))
fi

# Installing over a previous binary that cannot report a version keeps the binary
# and its sha record but writes no .prev.version at all — never an empty one.
mkdir -p "$work/broken-prev"
printf '#!/bin/sh\nexit 1\n' > "$work/broken-prev/codegraphV"
chmod +x "$work/broken-prev/codegraphV"
printf 'previous marker\n' > "$work/broken-prev/codegraphV.sha256"
set +e
out=$(STUB_OS=Linux STUB_ARCH=x86_64 RELEASE="$work/release" GH_LOG="$work/gh.log" PATH="$work/serve:$PATH" TMPDIR="$work" \
  CODEGRAPHV_VERSION=v0.0.13 CODEGRAPHV_INSTALL_DIR="$work/broken-prev" sh "$installer" 2>&1)
status=$?
set -e
if [ "$status" -eq 0 ] && [ -x "$work/broken-prev/codegraphV.prev" ] \
  && [ ! -e "$work/broken-prev/codegraphV.prev.version" ] \
  && [ "$(cat "$work/broken-prev/codegraphV.prev.sha256" 2>/dev/null || true)" = "previous marker" ]; then
  echo "ok   a previous binary that cannot run leaves no empty .prev.version"
else
  echo "FAIL broken previous binary: exit $status, left '$(ls -A "$work/broken-prev")', output: $out"
  failures=$((failures + 1))
fi

# The install lock: a fresh lock refuses a second installer and is left alone; a
# stale lock is taken over and released, so a crashed install cannot deadlock later
# ones.
mkdir "$work/local/.codegraphV.install.lock"
set +e
out=$(STUB_OS=Linux STUB_ARCH=x86_64 RELEASE="$work/release" GH_LOG="$work/gh.log" PATH="$work/serve:$PATH" TMPDIR="$work" \
  CODEGRAPHV_VERSION=v0.0.13 CODEGRAPHV_INSTALL_DIR="$work/local" sh "$installer" 2>&1)
status=$?
set -e
if [ "$status" -eq 1 ] && printf '%s' "$out" | grep -q "Another codegraphV install is in progress" \
  && [ -d "$work/local/.codegraphV.install.lock" ]; then
  echo "ok   a fresh install lock refuses a second installer"
else
  echo "FAIL fresh lock: exit $status, output: $out"
  failures=$((failures + 1))
fi
touch -t 202001010000 "$work/local/.codegraphV.install.lock"
set +e
out=$(STUB_OS=Linux STUB_ARCH=x86_64 RELEASE="$work/release" GH_LOG="$work/gh.log" PATH="$work/serve:$PATH" TMPDIR="$work" \
  CODEGRAPHV_VERSION=v0.0.13 CODEGRAPHV_INSTALL_DIR="$work/local" sh "$installer" 2>&1)
status=$?
set -e
if [ "$status" -eq 0 ] && [ ! -e "$work/local/.codegraphV.install.lock" ]; then
  echo "ok   a stale install lock is taken over and released"
else
  echo "FAIL stale lock: exit $status, output: $out"
  failures=$((failures + 1))
fi

set +e
out=$(STUB_OS=Linux STUB_ARCH=x86_64 RELEASE="$work/release" GH_LOG="$work/gh.log" GH_EXIT=1 PATH="$work/serve:$PATH" TMPDIR="$work" \
  CODEGRAPHV_VERIFY_ATTESTATION=1 CODEGRAPHV_VERSION=v0.0.13 CODEGRAPHV_INSTALL_DIR="$work/attest-fail" sh "$installer" 2>&1)
status=$?
set -e
if [ "$status" -eq 1 ] && printf '%s' "$out" | grep -q "Attestation verification failed" \
  && [ ! -e "$work/attest-fail/codegraphV" ]; then
  echo "ok   a failing attestation installs nothing when the check is asked for"
else
  echo "FAIL attestation failure: exit $status, output: $out"
  failures=$((failures + 1))
fi
set +e
out=$(STUB_OS=Linux STUB_ARCH=x86_64 RELEASE="$work/release" GH_LOG="$work/gh.log" PATH="$work/serve:$PATH" TMPDIR="$work" \
  CODEGRAPHV_VERIFY_ATTESTATION=1 CODEGRAPHV_GH="$work/no-such-gh" CODEGRAPHV_VERSION=v0.0.13 CODEGRAPHV_INSTALL_DIR="$work/no-gh" sh "$installer" 2>&1)
status=$?
set -e
if [ "$status" -eq 1 ] && printf '%s' "$out" | grep -q "needs the GitHub CLI" \
  && [ ! -e "$work/no-gh/codegraphV" ]; then
  echo "ok   a missing gh installs nothing when the check is asked for"
else
  echo "FAIL missing gh: exit $status, output: $out"
  failures=$((failures + 1))
fi
set +e
rm -f "$work/gh.log"
out=$(STUB_OS=Linux STUB_ARCH=x86_64 RELEASE="$work/release" GH_LOG="$work/gh.log" PATH="$work/serve:$PATH" TMPDIR="$work" \
  CODEGRAPHV_VERIFY_ATTESTATION=1 CODEGRAPHV_VERSION=v0.0.13 CODEGRAPHV_INSTALL_DIR="$work/attested" sh "$installer" 2>&1)
status=$?
set -e
if [ "$status" -eq 0 ] && [ -x "$work/attested/codegraphV" ] \
  && grep -q "attestation verify .*codegraphV-v0.0.13-linux-x64.tar.gz -R UntaDotMy/codegraphV --signer-workflow UntaDotMy/codegraphV/.github/workflows/rust-release.yml" "$work/gh.log" 2>/dev/null; then
  echo "ok   the check asked for is pinned to this repository's release workflow"
else
  echo "FAIL attestation asked for: exit $status, gh ran with '$(cat "$work/gh.log" 2>/dev/null)', output: $out"
  failures=$((failures + 1))
fi

mkdir -p "$work/release-arm64/codegraphV-v0.0.13-linux-arm64"
printf '#!/bin/sh\necho "codegraphV 0.0.13"\n' > "$work/release-arm64/codegraphV-v0.0.13-linux-arm64/codegraphV"
chmod +x "$work/release-arm64/codegraphV-v0.0.13-linux-arm64/codegraphV"
tar -czf "$work/release-arm64/codegraphV-v0.0.13-linux-arm64.tar.gz" -C "$work/release-arm64" codegraphV-v0.0.13-linux-arm64
printf '%s  codegraphV-v0.0.13-linux-arm64.tar.gz\n' "$(sha "$work/release-arm64/codegraphV-v0.0.13-linux-arm64.tar.gz")" > "$work/release-arm64/SHA256SUMS"
set +e
out=$(STUB_OS=Linux STUB_ARCH=aarch64 RELEASE="$work/release-arm64" GH_LOG="$work/gh.log" PATH="$work/serve:$PATH" TMPDIR="$work" \
  CODEGRAPHV_VERSION=v0.0.13 CODEGRAPHV_INSTALL_DIR="$work/local-arm64" sh "$installer" 2>&1)
status=$?
set -e
if [ "$status" -eq 0 ] && [ -x "$work/local-arm64/codegraphV" ] \
  && [ "$(cat "$work/local-arm64/codegraphV.sha256")" = "$(sha "$work/release-arm64/codegraphV-v0.0.13-linux-arm64/codegraphV")" ]; then
  echo "ok   a local Linux arm64 install fetches the arm64 archive"
else
  echo "FAIL arm64 local install: exit $status, output: $out"
  failures=$((failures + 1))
fi
printf '%s  codegraphV-v0.0.13-linux-x64.tar.gz\n' "$(sha "$work/release-arm64/codegraphV-v0.0.13-linux-arm64.tar.gz")" > "$work/release-arm64/SHA256SUMS"
set +e
out=$(STUB_OS=Linux STUB_ARCH=aarch64 RELEASE="$work/release-arm64" GH_LOG="$work/gh.log" PATH="$work/serve:$PATH" TMPDIR="$work" \
  CODEGRAPHV_VERSION=v0.0.13 CODEGRAPHV_INSTALL_DIR="$work/no-checksum" sh "$installer" 2>&1)
status=$?
set -e
if [ "$status" -eq 1 ] && printf '%s' "$out" | grep -q "no single checksum entry" \
  && [ ! -e "$work/no-checksum/codegraphV" ]; then
  echo "ok   a missing SHA256SUMS entry fails closed and installs nothing"
else
  echo "FAIL missing checksum entry: exit $status, output: $out"
  failures=$((failures + 1))
fi

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed"
  exit 1
fi
echo "all install-rust.sh platform checks passed"
