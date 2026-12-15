#!/bin/sh
# Verify a release zip made by scripts/package.sh.
# usage: scripts/verify-package.sh ZIP
# Unpacks the zip, checks that `agents-bridge status` reports "not running"
# (exit 1), and that `agents-bridge-gedit <file>` runs as the editor (exit 0
# with the fallback editor `true`), which proves the gedit name selects editor
# mode.
set -eu

[ $# -eq 1 ] || { echo "usage: $0 ZIP" >&2; exit 2; }
zip="$1"
[ -f "$zip" ] || { echo "zip not found: $zip" >&2; exit 1; }
zip=$(cd "$(dirname "$zip")" && pwd)/$(basename "$zip")

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/unpack" "$tmp/state"
(cd "$tmp/unpack" && unzip -q "$zip")

fail() { echo "verify-package: FAIL: $*" >&2; exit 1; }

for f in agents-bridge agents-bridge-gedit; do
    [ -f "$tmp/unpack/$f" ] || fail "missing $f in zip"
    chmod +x "$tmp/unpack/$f"
done

export AGENTS_BRIDGE_DIR="$tmp/state"
unset AGENTS_BRIDGE_AGENT HERDR_PANE_ID HC_TERMINAL_ID || true

rc=0
output=$("$tmp/unpack/agents-bridge" status) || rc=$?
[ "$rc" -eq 1 ] || fail "status exit code $rc, expected 1 (output: $output)"
case "$output" in
    *"not running"*) ;;
    *) fail "status output lacks 'not running': $output" ;;
esac

echo "draft" > "$tmp/prompt.md"
rc=0
AGENTS_BRIDGE_FALLBACK_EDITOR=true "$tmp/unpack/agents-bridge-gedit" "$tmp/prompt.md" || rc=$?
[ "$rc" -eq 0 ] || fail "agents-bridge-gedit exit code $rc, expected 0"

echo "verify-package: OK ($zip)"
