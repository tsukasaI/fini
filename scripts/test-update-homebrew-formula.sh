#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SCRIPT="$REPO_ROOT/scripts/update-homebrew-formula.sh"
WORKDIR="$(mktemp -d "${TMPDIR:-/tmp}/fini-homebrew-test.XXXXXX")"
trap 'rm -rf "$WORKDIR"' EXIT

if command -v sha256sum >/dev/null 2>&1; then
  SHA256() { sha256sum "$@"; }
else
  SHA256() { shasum -a 256 "$@"; }
fi

# Isolated fake repo root so a failed run can never touch the real
# HomebrewFormula/fini.rb.
FAKE_REPO="$WORKDIR/repo"
mkdir -p "$FAKE_REPO/scripts" "$FAKE_REPO/HomebrewFormula"
cp "$SCRIPT" "$FAKE_REPO/scripts/update-homebrew-formula.sh"
FORMULA="$FAKE_REPO/HomebrewFormula/fini.rb"

ASSETS_DIR="$WORKDIR/assets"
mkdir -p "$ASSETS_DIR"
for target in x86_64-apple-darwin aarch64-apple-darwin x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
  echo "fake binary for $target" > "$ASSETS_DIR/fini-$target.tar.gz"
done
(cd "$ASSETS_DIR" && SHA256 fini-*.tar.gz > checksums.txt)

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

reset_formula() {
  echo "sentinel: pre-existing content" > "$FORMULA"
}

run_script() {
  (cd "$FAKE_REPO" && bash scripts/update-homebrew-formula.sh "$1" "$ASSETS_DIR")
}

# Sets STATUS to the exit code of run_script; stderr goes to $1, stdout is dropped.
run_status() {
  local errfile="$1"
  shift
  set +e
  run_script "$@" >/dev/null 2>"$errfile"
  STATUS=$?
  set -e
}

# $1 = label for failure messages, $2 = version that must exit 2 and leave the formula untouched.
assert_rejected() {
  reset_formula
  run_status /dev/null "$2"
  [ "$STATUS" -eq 2 ] || fail "$1 '$2' did not exit 2 (got $STATUS)"
  [ "$(cat "$FORMULA")" = "sentinel: pre-existing content" ] || fail "formula file was modified by $1 '$2'"
}

MALICIOUS='0.5.0"; echo pwned; x="'
assert_rejected "malicious version" "$MALICIOUS"
echo "PASS: malicious version (quote injection) rejected with exit 2, formula untouched"

MALICIOUS2='1.0.0; rm -rf /`'
assert_rejected "malicious version" "$MALICIOUS2"
echo "PASS: malicious version (shell metacharacters) rejected with exit 2, formula untouched"

for bad in "" $'0.5.0\n' "v0.5.0"; do
  assert_rejected "invalid version" "$bad"
done
echo "PASS: empty string, trailing newline, and unstripped 'v' prefix all rejected"

reset_formula
run_script "0.5.0" >/dev/null 2>&1
grep -q 'version "0.5.0"' "$FORMULA" || fail "valid version '0.5.0' was not embedded in the formula"
echo "PASS: valid version '0.5.0' accepted and embedded"

reset_formula
run_script "0.5.0-rc.1" >/dev/null 2>&1
grep -q 'version "0.5.0-rc.1"' "$FORMULA" || fail "valid pre-release version '0.5.0-rc.1' was not embedded in the formula"
echo "PASS: valid pre-release version '0.5.0-rc.1' accepted and embedded"

reset_formula
cp "$ASSETS_DIR/checksums.txt" "$WORKDIR/checksums.full"
grep -v 'aarch64-unknown-linux-gnu' "$WORKDIR/checksums.full" > "$ASSETS_DIR/checksums.txt"
run_status "$WORKDIR/missing-entry.err" "0.5.0"
cp "$WORKDIR/checksums.full" "$ASSETS_DIR/checksums.txt"
[ "$STATUS" -eq 1 ] || fail "checksums.txt without one tarball did not exit 1 (got $STATUS)"
# The reason, not just the exit code: `sha256sum -c` failing also exits 1.
grep -q 'no entry for fini-aarch64-unknown-linux-gnu.tar.gz' "$WORKDIR/missing-entry.err" || fail "the missing checksums.txt entry was not the reported reason"
[ "$(cat "$FORMULA")" = "sentinel: pre-existing content" ] || fail "formula file was modified although a tarball was not in checksums.txt"
echo "PASS: a tarball missing from checksums.txt is rejected with exit 1, formula untouched"

echo "All tests passed."
