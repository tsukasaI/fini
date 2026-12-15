#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ACTION="$REPO_ROOT/action.yaml"
WORKDIR="$(mktemp -d "${TMPDIR:-/tmp}/fini-action-run-test.XXXXXX")"
trap 'rm -rf "$WORKDIR"' EXIT

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

BLOCK="$WORKDIR/run-step.sh"
awk '
  /^    - name: Run fini$/ { step = 1; next }
  step && /^      run: \|$/ { inrun = 1; next }
  inrun {
    if ($0 ~ /^        /) { sub(/^        /, ""); print }
    else if ($0 ~ /^[ ]*$/) { print "" }
    else { exit }
  }
' "$ACTION" > "$BLOCK"
[ -s "$BLOCK" ] || fail "no run block found for the 'Run fini' step in action.yaml"

BIN="$WORKDIR/bin"
mkdir -p "$BIN"
cat > "$BIN/fini" <<'EOF'
#!/usr/bin/env bash
echo "fake-args: $*"
if [ -n "${FAKE_FINI_NO_NEWLINE:-}" ]; then
  printf 'fake-stdout-partial'
  printf 'fake-stderr-partial' >&2
else
  echo "fake-stdout-line"
  echo "fake-stderr-line" >&2
fi
exit "${FAKE_FINI_EXIT:-0}"
EOF
chmod +x "$BIN/fini"

# Sets STATUS to the block's exit code; its stdout goes to $1, stderr is dropped.
# Remaining arguments are NAME=VALUE environment settings for the run.
run_block() {
  local outfile="$1"
  shift
  set +e
  env PATH="$BIN:$PATH" FINI_CHECK=true FINI_FILES='src tests' "$@" bash "$BLOCK" >"$outfile" 2>/dev/null
  STATUS=$?
  set -e
}

line_of() {
  grep -nFx -- "$2" "$1" | cut -d: -f1 | sed -n 1p
}

first_line() { sed -n 1p "$1"; }
last_line() { awk 'END { print }' "$1"; }

assert_framed() {
  local out="$1" first last token
  first="$(first_line "$out")"
  last="$(last_line "$out")"
  printf '%s\n' "$first" | grep -Eq '^::stop-commands::[0-9a-f]{32}$' || fail "first line is not a stop-commands line: $first"
  token="${first#::stop-commands::}"
  [ "$last" = "::$token::" ] || fail "last line is not the resume line for the same token: $last"
  TOKEN="$token"
}

OUT="$WORKDIR/out.txt"

run_block "$OUT" FAKE_FINI_EXIT=0
assert_framed "$OUT"
total="$(wc -l < "$OUT" | tr -d ' ')"
for expected in "fake-stdout-line" "fake-stderr-line"; do
  n="$(line_of "$OUT" "$expected" || true)"
  [ -n "$n" ] || fail "'$expected' missing from the block's stdout"
  [ "$n" -gt 1 ] && [ "$n" -lt "$total" ] || fail "'$expected' is not between the stop and resume lines"
done
echo "PASS: output is framed by stop-commands and resume lines, stdout and stderr both inside"

for code in 0 1 2; do
  run_block "$OUT" FAKE_FINI_EXIT="$code"
  [ "$STATUS" -eq "$code" ] || fail "fini exit $code became $STATUS"
  assert_framed "$OUT"
done
echo "PASS: exit codes 0, 1 and 2 pass through, each with the resume line"

run_block "$OUT" FAKE_FINI_EXIT=1 FAKE_FINI_NO_NEWLINE=1
assert_framed "$OUT"
grep -q 'fake-stdout-partial' "$OUT" || fail "output without a final newline was lost"
grep -qx 'fake-stdout-partialfake-stderr-partial' "$OUT" || fail "unterminated output was not kept before the resume line"
echo "PASS: output without a final newline still leaves the resume line on its own line"

run_block "$OUT"
assert_framed "$OUT"
first_token="$TOKEN"
run_block "$OUT"
assert_framed "$OUT"
[ "$first_token" != "$TOKEN" ] || fail "two runs used the same token"
echo "PASS: two runs use different tokens"

run_block "$OUT" FINI_CHECK=true FINI_FILES='src tests'
grep -qFx 'fake-args: --check -- src tests' "$OUT" || fail "FINI_CHECK=true did not run 'fini --check -- src tests'"
run_block "$OUT" FINI_CHECK=false FINI_FILES='src tests'
grep -qFx 'fake-args: -- src tests' "$OUT" || fail "FINI_CHECK=false did not run 'fini -- src tests'"
echo "PASS: FINI_CHECK selects --check and the files follow --"

echo "All tests passed."
