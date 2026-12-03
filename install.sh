#!/usr/bin/env bash
# Builds regesta and installs a copy of the binary into ~/.local/bin (or <root>/bin).
# Usage: ./install.sh [root]      # default root: ~/.local
#
# A copy, never a symlink into this checkout (owner decision, 2026-10-07): a
# symlinked tool changes the moment its checkout changes branch. `cargo install --force`
# replaces a link itself and leaves its target alone (checked 2026-10-07).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="${1:-$HOME/.local}"

# Baked in so `regesta --version` names the commit it was built from.
sha="$(git -C "$here" rev-parse --short HEAD 2>/dev/null || echo unknown)"
if [ -n "$(git -C "$here" status --porcelain 2>/dev/null)" ]; then sha="$sha-dirty"; fi
date="$(git -C "$here" log -1 --format=%cd --date=short 2>/dev/null || date +%Y-%m-%d)"

REGESTA_BUILD_SHA="$sha" REGESTA_BUILD_DATE="$date" \
  cargo install --path "$here" --root "$root" --locked --force --quiet
echo "installed $("$root/bin/regesta" --version) at $root/bin/regesta"
case ":$PATH:" in
  *":$root/bin:"*) ;;
  *) echo "Note: $root/bin is not on your PATH." ;;
esac
