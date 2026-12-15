#!/bin/sh
# Package a built agents-bridge binary into a release zip (unix).
# usage: scripts/package.sh [--bin PATH] [--out DIR] [--target TRIPLE]
# Produces DIR/agents-bridge-<version>-<target>.zip holding agents-bridge and
# agents-bridge-gedit.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
bin="$root/target/release/agents-bridge"
out="dist"
target=""
while [ $# -gt 0 ]; do
    case "$1" in
        --bin) [ $# -ge 2 ] || { echo "--bin needs a value" >&2; exit 2; }; bin="$2"; shift 2 ;;
        --out) [ $# -ge 2 ] || { echo "--out needs a value" >&2; exit 2; }; out="$2"; shift 2 ;;
        --target) [ $# -ge 2 ] || { echo "--target needs a value" >&2; exit 2; }; target="$2"; shift 2 ;;
        -h|--help) echo "usage: $0 [--bin PATH] [--out DIR] [--target TRIPLE]"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

[ -f "$bin" ] || { echo "binary not found: $bin" >&2; exit 1; }
command -v zip >/dev/null 2>&1 || { echo "zip not found" >&2; exit 1; }

version=$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
[ -n "$version" ] || { echo "cannot read version from Cargo.toml" >&2; exit 1; }
if [ -z "$target" ]; then
    target=$(rustc -vV | sed -n 's/^host: *//p')
fi
[ -n "$target" ] || { echo "cannot determine target; pass --target" >&2; exit 1; }

mkdir -p "$out"
out=$(cd "$out" && pwd)
name="agents-bridge-$version-$target"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

cp "$bin" "$stage/agents-bridge"
chmod +x "$stage/agents-bridge"
# Hardlink so the gedit name selects editor mode; copy if linking fails.
# zip stores a hardlinked pair as two separate entries, which is expected:
# scripts/install.sh re-creates the hardlink when it installs the binaries.
ln -f "$stage/agents-bridge" "$stage/agents-bridge-gedit" 2>/dev/null ||
    cp "$stage/agents-bridge" "$stage/agents-bridge-gedit"

rm -f "$out/$name.zip"
(cd "$stage" && zip -q -X "$out/$name.zip" agents-bridge agents-bridge-gedit)
echo "$out/$name.zip"
