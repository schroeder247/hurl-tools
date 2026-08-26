#!/bin/bash
# Hurl Tools Installer
# Usage: curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash

set -euo pipefail

VERSION="${HURL_TOOLS_VERSION:-latest}"
INSTALL_DIR="${HURL_TOOLS_INSTALL_DIR:-$HOME/.local/bin}"

# Detect OS and architecture
OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH="$(uname -m)"

case "$OS" in
    linux)
        case "$ARCH" in
            x86_64) TARGET="x86_64-unknown-linux-gnu" ;;
            aarch64) TARGET="aarch64-unknown-linux-gnu" ;;
            *) echo "Unsupported architecture: $ARCH"; exit 1 ;;
        esac
        ;;
    darwin)
        case "$ARCH" in
            x86_64) TARGET="x86_64-apple-darwin" ;;
            arm64) TARGET="aarch64-apple-darwin" ;;
            *) echo "Unsupported architecture: $ARCH"; exit 1 ;;
        esac
        ;;
    *)
        echo "Unsupported OS: $OS"
        exit 1
        ;;
esac

echo "Installing hurl-tools for $TARGET..."

# Get latest version if not specified
if [ "$VERSION" = "latest" ]; then
    if command -v jq &>/dev/null; then
        VERSION=$(curl -fsSL https://api.github.com/repos/schroeder247/hurl-tools/releases/latest | jq -r '.tag_name' | sed 's/^v//')
    else
        VERSION=$(curl -fsSL https://api.github.com/repos/schroeder247/hurl-tools/releases/latest | grep '"tag_name"' | sed -E 's/.*"v?([^"]+)".*/\1/')
    fi

    if [ -z "$VERSION" ]; then
        echo "Error: Failed to determine latest version"
        exit 1
    fi
fi

echo "Version: $VERSION"

# Download
ARCHIVE="hurl-tools-${VERSION}-${TARGET}.tar.gz"
URL="https://github.com/schroeder247/hurl-tools/releases/download/v${VERSION}/${ARCHIVE}"

echo "Downloading from $URL..."
TMPDIR=$(mktemp -d)
curl -fsSL "$URL" -o "$TMPDIR/$ARCHIVE" || { echo "Error: Download failed"; exit 1; }

# Extract
echo "Extracting..."
tar -xzf "$TMPDIR/$ARCHIVE" -C "$TMPDIR" || { echo "Error: Extraction failed"; exit 1; }

# Install
echo "Installing to $INSTALL_DIR..."
mkdir -p "$INSTALL_DIR"
cp "$TMPDIR/hurl-tools-${VERSION}-${TARGET}/hurl-lsp" "$INSTALL_DIR/"
cp "$TMPDIR/hurl-tools-${VERSION}-${TARGET}/hurl-dap" "$INSTALL_DIR/"
cp "$TMPDIR/hurl-tools-${VERSION}-${TARGET}/hurl-runner" "$INSTALL_DIR/"
chmod +x "$INSTALL_DIR/hurl-lsp" "$INSTALL_DIR/hurl-dap" "$INSTALL_DIR/hurl-runner"

# Cleanup
rm -rf "$TMPDIR"

echo ""
echo "hurl-tools $VERSION installed successfully!"
echo ""
echo "Installed binaries:"
echo "  - $INSTALL_DIR/hurl-lsp"
echo "  - $INSTALL_DIR/hurl-dap"
echo "  - $INSTALL_DIR/hurl-runner"
echo ""
echo "Make sure $INSTALL_DIR is in your PATH:"
echo "  export PATH=\"\$PATH:$INSTALL_DIR\""
