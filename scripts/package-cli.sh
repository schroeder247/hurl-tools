#!/usr/bin/env bash
# Packs the hurl-tools binaries that the VSIX builds produced into the release's CLI
# archives, one per platform, which scripts/install.sh downloads.
#
# Usage: scripts/package-cli.sh <version> <bins-dir> <out-dir>
#   bins-dir holds bin-<platform>/hurl-tools[.exe] (the "bin-*" artifacts of vscode.yml).
#
# Each archive unpacks to hurl-tools-<version>-<platform>/ with:
#   hurl-tools                        everything: run, hurl, lsp, dap, mcp, check, ...
#   hurl-lsp, hurl-dap, hurl-runner   small launchers for editors that look these up on
#                                     PATH (Helix, other LSP/DAP clients): they run hurl-tools lsp/dap/run
#   LICENSE, NOTICE, README.md
# Output: <out-dir>/hurl-tools-<version>-<platform>.tar.gz (.zip for win32-*)
set -euo pipefail

version="${1:?usage: package-cli.sh <version> <bins-dir> <out-dir>}"
bins="$(cd "${2:?bins-dir}" && pwd)"
mkdir -p "${3:?out-dir}"
out="$(cd "$3" && pwd)"
root="$(cd "$(dirname "$0")/.." && pwd)"

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

found=0
for dir in "$bins"/bin-*/; do
  platform="$(basename "$dir")"
  platform="${platform#bin-}"
  name="hurl-tools-$version-$platform"
  pkg="$stage/$name"
  mkdir -p "$pkg"
  cp "$root/LICENSE" "$root/NOTICE" "$root/README.md" "$pkg/"
  case "$platform" in
    win32-*)
      cp "$dir/hurl-tools.exe" "$pkg/"
      for pair in lsp:lsp dap:dap runner:run; do
        printf '@"%%~dp0hurl-tools.exe" %s %%*\r\n' "${pair#*:}" > "$pkg/hurl-${pair%%:*}.cmd"
      done
      (cd "$stage" && zip -qr "$out/$name.zip" "$name")
      echo "Built $out/$name.zip"
      ;;
    *)
      cp "$dir/hurl-tools" "$pkg/"
      for pair in lsp:lsp dap:dap runner:run; do
        printf '#!/bin/sh\nexec "$(dirname "$0")/hurl-tools" %s "$@"\n' "${pair#*:}" > "$pkg/hurl-${pair%%:*}"
      done
      # Artifacts drop the executable bit.
      chmod 755 "$pkg/hurl-tools" "$pkg/hurl-lsp" "$pkg/hurl-dap" "$pkg/hurl-runner"
      tar -C "$stage" --owner=0 --group=0 -czf "$out/$name.tar.gz" "$name"
      echo "Built $out/$name.tar.gz"
      ;;
  esac
  found=$((found + 1))
done

[ "$found" -gt 0 ] || { echo "No bin-* folders in $bins" >&2; exit 1; }
