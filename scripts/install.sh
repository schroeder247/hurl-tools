#!/usr/bin/env bash
# Installs hurl-tools from a GitHub release (Linux and macOS).
#
#   curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash
#
# Environment:
#   HURL_TOOLS_VERSION      version to install, e.g. 0.1.0 (default: the newest release,
#                           pre-releases included)
#   HURL_TOOLS_INSTALL_DIR  where to put the binaries (default: ~/.local/bin)
#   GITHUB_TOKEN / GH_TOKEN used, if set, to look up the newest release (avoids GitHub's
#                           anonymous rate limit on shared CI runners)
#
# Installs hurl-tools, plus hurl-lsp, hurl-dap and hurl-runner launchers for editors that
# look those up on PATH. The download is checked against the release's SHA256SUMS.
set -euo pipefail

REPO="schroeder247/hurl-tools"
VERSION="${HURL_TOOLS_VERSION:-latest}"
VERSION="${VERSION#v}"
INSTALL_DIR="${HURL_TOOLS_INSTALL_DIR:-$HOME/.local/bin}"

fail() { echo "hurl-tools install: $*" >&2; exit 1; }
command -v curl >/dev/null || fail "curl is required"
command -v tar >/dev/null || fail "tar is required"

os="$(uname -s)"
arch="$(uname -m)"
case "$os" in
  Linux)
    case "$arch" in
      x86_64 | amd64) platform=linux-x64 ;;
      aarch64 | arm64) platform=linux-arm64 ;;
      *) fail "no build for Linux $arch" ;;
    esac
    # musl systems (Alpine) get the musl build.
    if [ "$platform" = linux-x64 ] && { [ -f /etc/alpine-release ] || grep -qi musl <<<"$(ldd --version 2>&1 || true)"; }; then
      platform=alpine-x64
    fi
    ;;
  Darwin)
    case "$arch" in
      x86_64) platform=darwin-x64 ;;
      arm64) platform=darwin-arm64 ;;
      *) fail "no build for macOS $arch" ;;
    esac
    ;;
  *) fail "no build for $os; on Windows, download the .zip from https://github.com/$REPO/releases" ;;
esac

token="${GITHUB_TOKEN:-${GH_TOKEN:-}}"
api() {
  if [ -n "$token" ]; then
    curl -fsSL -H "Authorization: Bearer $token" -H "Accept: application/vnd.github+json" "$1"
  else
    curl -fsSL -H "Accept: application/vnd.github+json" "$1"
  fi
}

if [ "$VERSION" = latest ]; then
  # /releases lists pre-releases too (/releases/latest does not), newest first.
  VERSION="$(api "https://api.github.com/repos/$REPO/releases?per_page=10" \
    | grep -oE '"tag_name": *"v[^"]+"' | head -1 | sed -E 's/.*"v([^"]+)"/\1/')" || true
  [ -n "$VERSION" ] || fail "could not find the newest release of $REPO (set HURL_TOOLS_VERSION, or GITHUB_TOKEN if rate limited)"
fi

name="hurl-tools-$VERSION-$platform"
base="https://github.com/$REPO/releases/download/v$VERSION"
echo "Installing hurl-tools $VERSION ($platform) into $INSTALL_DIR"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "$base/$name.tar.gz" -o "$tmp/$name.tar.gz" || fail "download failed: $base/$name.tar.gz"
curl -fsSL "$base/SHA256SUMS" -o "$tmp/SHA256SUMS" || fail "download failed: $base/SHA256SUMS"

expected="$(awk -v f="$name.tar.gz" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")"
[ -n "$expected" ] || fail "$name.tar.gz is not in SHA256SUMS"
if command -v sha256sum >/dev/null; then
  actual="$(sha256sum "$tmp/$name.tar.gz" | cut -d' ' -f1)"
else
  actual="$(shasum -a 256 "$tmp/$name.tar.gz" | cut -d' ' -f1)"
fi
[ "$actual" = "$expected" ] || fail "checksum mismatch for $name.tar.gz"

tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
mkdir -p "$INSTALL_DIR"
for f in hurl-tools hurl-lsp hurl-dap hurl-runner; do
  install -m 755 "$tmp/$name/$f" "$INSTALL_DIR/$f"
done

"$INSTALL_DIR/hurl-tools" --version >/dev/null || fail "the installed hurl-tools does not run on this system"
echo "Installed: $("$INSTALL_DIR/hurl-tools" --version)"
echo "  $INSTALL_DIR/hurl-tools (and hurl-lsp, hurl-dap, hurl-runner)"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) echo "Add $INSTALL_DIR to your PATH: export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
esac
