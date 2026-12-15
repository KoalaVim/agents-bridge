#!/bin/sh
# Install agents-bridge and its agents-bridge-gedit entry point.
# usage: scripts/install.sh [--prefix DIR] [--bin PATH]
set -eu

prefix="${HOME:-}/.local"
bin=""
while [ $# -gt 0 ]; do
    case "$1" in
        --prefix) [ $# -ge 2 ] || { echo "--prefix needs a value" >&2; exit 2; }; prefix="$2"; shift 2 ;;
        --bin) [ $# -ge 2 ] || { echo "--bin needs a value" >&2; exit 2; }; bin="$2"; shift 2 ;;
        -h|--help) echo "usage: $0 [--prefix DIR] [--bin PATH]"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

if [ -z "$bin" ]; then
    root=$(cd "$(dirname "$0")/.." && pwd)
    (cd "$root" && cargo build --release)
    bin="$root/target/release/agents-bridge"
fi
[ -f "$bin" ] || { echo "binary not found: $bin" >&2; exit 1; }

dest="$prefix/bin"
mkdir -p "$dest"
tmp="$dest/.agents-bridge.$$"
trap 'rm -f "$tmp" "$tmp.gedit"' EXIT
cp "$bin" "$tmp"
chmod +x "$tmp"
mv -f "$tmp" "$dest/agents-bridge"

# Hardlink so the gedit name selects editor mode; copy if linking fails.
if ln -f "$dest/agents-bridge" "$tmp.gedit" 2>/dev/null; then
    :
else
    cp "$dest/agents-bridge" "$tmp.gedit"
    chmod +x "$tmp.gedit"
fi
mv -f "$tmp.gedit" "$dest/agents-bridge-gedit"

echo "Installed $dest/agents-bridge and $dest/agents-bridge-gedit"
echo "Add this to your shell profile:"
echo "  export EDITOR=$dest/agents-bridge-gedit"
