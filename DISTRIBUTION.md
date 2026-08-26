# Distribution Guide

This document explains how to build, package, and distribute hurl-tools for various platforms.

## Supported Platforms

| Platform | Architecture | Binary | Package Formats |
|----------|--------------|--------|-----------------|
| Linux | x86_64 | glibc, musl (static) | .tar.gz, .deb, .rpm, AUR |
| Linux | aarch64 | glibc | .tar.gz |
| macOS | x86_64 | - | .tar.gz, Homebrew |
| macOS | aarch64 (M1+) | - | .tar.gz, Homebrew |
| Windows | x86_64 | MSVC | .zip |

## Quick Install

### Script (Linux/macOS)

```bash
curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash
```

Or with custom options:
```bash
HURL_TOOLS_VERSION=0.1.0 HURL_TOOLS_INSTALL_DIR=/usr/local/bin ./install.sh
```

### Homebrew (macOS/Linux)

```bash
brew tap schroeder247/tap
brew install hurl-tools
```

### Arch Linux (AUR)

```bash
yay -S hurl-tools
# or
paru -S hurl-tools
```

### Debian/Ubuntu

```bash
# Download the .deb from releases
wget https://github.com/schroeder247/hurl-tools/releases/download/v0.1.0/hurl-tools_0.1.0_amd64.deb
sudo dpkg -i hurl-tools_0.1.0_amd64.deb
```

### Windows

1. Download `hurl-tools-VERSION-x86_64-pc-windows-msvc.zip` from releases
2. Extract to a directory (e.g., `C:\Program Files\hurl-tools`)
3. Add to PATH

### Cargo (from source)

```bash
cargo install --git https://github.com/schroeder247/hurl-tools hurl-lsp
cargo install --git https://github.com/schroeder247/hurl-tools hurl-dap
cargo install --git https://github.com/schroeder247/hurl-tools hurl-runner
```

## Building from Source

### Prerequisites

- Rust 1.75+ (install via [rustup](https://rustup.rs))
- C compiler (gcc, clang, or MSVC on Windows)

### Standard Build

```bash
git clone https://github.com/schroeder247/hurl-tools
cd hurl-tools
cargo build --release
```

Binaries will be in `target/release/`.

### Cross-Compilation

#### Linux ARM64 (from x86_64)

```bash
# Install cross
cargo install cross

# Build
cross build --release --target aarch64-unknown-linux-gnu
```

#### Static Linux Binary (musl)

```bash
# Install musl toolchain
sudo apt install musl-tools

# Add target
rustup target add x86_64-unknown-linux-musl

# Build
cargo build --release --target x86_64-unknown-linux-musl
```

#### Windows (from Linux)

```bash
# Install MinGW
sudo apt install mingw-w64

# Add target
rustup target add x86_64-pc-windows-gnu

# Build
cargo build --release --target x86_64-pc-windows-gnu
```

## Release Process

### 1. Update Version

Edit `Cargo.toml` in the workspace root:
```toml
[workspace.package]
version = "X.Y.Z"
```

### 2. Create Tag

```bash
git tag -a v0.1.0 -m "Release v0.1.0"
git push origin v0.1.0
```

### 3. GitHub Actions

The release workflow will automatically:
1. Build for all supported platforms
2. Create `.tar.gz` (Unix) and `.zip` (Windows) archives
3. Build `.deb` package for Debian/Ubuntu
4. Create a draft GitHub release with all artifacts

### 4. Publish Release

1. Go to GitHub Releases
2. Edit the draft release
3. Review the auto-generated release notes
4. Publish

## Package Maintenance

### Homebrew

After each release, update `packaging/homebrew/hurl-tools.rb`:
1. Update `version`
2. Update SHA256 checksums from `.sha256` files

Submit to homebrew-core or maintain your own tap.

### AUR

After each release, update `packaging/arch/PKGBUILD`:
1. Update `pkgver`
2. Update checksums
3. Test with `makepkg -si`
4. Push to AUR

### Debian Repository

For hosting your own APT repository, consider:
- [Gemfury](https://gemfury.com)
- [Cloudsmith](https://cloudsmith.io)
- Self-hosted with [reprepro](https://wiki.debian.org/DebianRepository/SetupWithReprepro)

## Binary Size Optimization

Current optimizations in `Cargo.toml`:

```toml
[profile.release]
lto = "fat"           # Link-time optimization
codegen-units = 1     # Better optimization, slower build
panic = "abort"       # Smaller binaries
opt-level = 3         # Maximum optimization
strip = "symbols"     # Remove debug symbols
```

### Further Size Reduction (optional)

```toml
[profile.release]
# ... existing settings ...

# UPX compression (post-build)
# upx --best target/release/hurl-lsp

# Or use cargo-bloat to analyze
# cargo bloat --release
```

## Verification

### Checksums

Each release includes `.sha256` files for verification:

```bash
# Linux/macOS
sha256sum -c hurl-tools-0.1.0-x86_64-unknown-linux-gnu.tar.gz.sha256

# Windows (PowerShell)
Get-FileHash .\hurl-tools-0.1.0-x86_64-pc-windows-msvc.zip -Algorithm SHA256
```

### Signatures (optional)

For GPG signing, add to the release workflow:

```yaml
- name: Sign release
  run: |
    echo "${{ secrets.GPG_PRIVATE_KEY }}" | gpg --import
    gpg --detach-sign --armor dist/*.tar.gz
```
