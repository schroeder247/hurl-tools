#!/usr/bin/env bash
# Builds a platform-specific VSIX with the hurl-tools binary bundled.
#
# Usage: scripts/package-vsix.sh <vsce-target> [rust-target]
#   vsce-target: win32-x64 | win32-arm64 | linux-x64 | linux-arm64 | alpine-x64 |
#                darwin-x64 | darwin-arm64
#   rust-target: defaults to the host target; pass one to cross-compile.
#
# Output: editors/vscode/hurl-<vsce-target>-<version>.vsix
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
vsce_target="${1:?usage: package-vsix.sh <vsce-target> [rust-target]}"
rust_target="${2:-}"

exe=""
case "$vsce_target" in win32-*) exe=".exe" ;; esac

cd "$root"
if [ -n "$rust_target" ]; then
  cargo build --release --locked -p hurl-tools-cli --target "$rust_target"
  bin="target/$rust_target/release/hurl-tools$exe"
else
  cargo build --release --locked -p hurl-tools-cli
  bin="target/release/hurl-tools$exe"
fi

ext="$root/editors/vscode"
rm -rf "$ext/bin"
mkdir -p "$ext/bin"
cp "$bin" "$ext/bin/hurl-tools$exe"
cp "$root/LICENSE" "$ext/LICENSE"
chmod +x "$ext/bin/hurl-tools$exe"

cd "$ext"
npm ci
version="$(node -p "require('./package.json').version")"
npx @vscode/vsce package --target "$vsce_target" -o "hurl-$vsce_target-$version.vsix"
echo "Built $ext/hurl-$vsce_target-$version.vsix"
