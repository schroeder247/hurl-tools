#!/usr/bin/env bash
# Builds a platform-specific VSIX with the hurl-tools binary bundled.
#
# Usage: scripts/package-vsix.sh <vsce-target> [rust-target]
#   vsce-target: win32-x64 | win32-arm64 | linux-x64 | linux-arm64 | alpine-x64 |
#                darwin-x64 | darwin-arm64
#   rust-target: defaults to the host target; pass one to cross-compile.
#
# Environment:
#   HURL_TOOLS_FEATURES  cargo features for hurl-tools, e.g. "static-openssl" on Linux.
#                        See .github/workflows/vscode.yml for what each platform uses.
#
# Output: editors/vscode/hurl-<vsce-target>-<version>.vsix
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
vsce_target="${1:?usage: package-vsix.sh <vsce-target> [rust-target]}"
rust_target="${2:-}"

exe=""
case "$vsce_target" in win32-*) exe=".exe" ;; esac

cd "$root"
features=()
[ -n "${HURL_TOOLS_FEATURES:-}" ] && features=(--features "$HURL_TOOLS_FEATURES")
if [ -n "$rust_target" ]; then
  cargo build --release --locked -p hurl-tools-cli ${features[@]+"${features[@]}"} --target "$rust_target"
  bin="target/$rust_target/release/hurl-tools$exe"
else
  cargo build --release --locked -p hurl-tools-cli ${features[@]+"${features[@]}"}
  bin="target/release/hurl-tools$exe"
fi

ext="$root/editors/vscode"
rm -rf "$ext/bin"
mkdir -p "$ext/bin"
cp "$bin" "$ext/bin/hurl-tools$exe"
cp "$root/LICENSE" "$ext/LICENSE"
cp "$root/NOTICE" "$ext/NOTICE"
chmod +x "$ext/bin/hurl-tools$exe"

cd "$ext"
npm ci
version="$(node -p "require('./package.json').version")"
# An odd minor version (0.1.x, 0.3.x) is a pre-release: the stores need it marked in the VSIX.
pre=()
[ $(( $(echo "$version" | cut -d. -f2) % 2 )) = 1 ] && pre=(--pre-release)
npx @vscode/vsce package --target "$vsce_target" ${pre[@]+"${pre[@]}"} -o "hurl-$vsce_target-$version.vsix"
echo "Built $ext/hurl-$vsce_target-$version.vsix"
