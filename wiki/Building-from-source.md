Build the `hurl-tools` binary and the VS Code extension yourself, to contribute or to run a
version that isn't released yet.

## What you need

- **Rust**, stable (the repository's `rust-toolchain.toml` picks it for you with rustup).
- **Node.js 22**, for the extension and the docs.
- **libxml2 and libcurl headers**, for Hurl:
  - Debian and Ubuntu: `sudo apt-get install pkg-config libxml2-dev libcurl4-openssl-dev`
  - Fedora: `sudo dnf install pkgconf libxml2-devel libcurl-devel`
  - macOS: nothing, they ship with the system.
  - Windows: use the same setup as the
    [VS Code extension workflow](https://github.com/schroeder247/hurl-tools/blob/main/.github/workflows/vscode.yml).

The first build also downloads a prebuilt V8 library for the script engine, so it needs
network access.

## The binary

```bash
git clone https://github.com/schroeder247/hurl-tools.git
cd hurl-tools
cargo build --release -p hurl-tools-cli     # target/release/hurl-tools
```

Put it on your `PATH`:

```bash
install -m 755 target/release/hurl-tools ~/.local/bin/
hurl-tools --version
```

`cargo build` with no `-p` also builds the standalone `hurl-lsp`, `hurl-dap` and
`hurl-runner` binaries, which some editor setups still use. `hurl-tools` has all of them
built in (`hurl-tools lsp`, `dap`, `run`).

## The VS Code extension

To work on it, open `editors/vscode` in VS Code and press <kbd>F5</kbd>: a second window
starts with the extension loaded from source.

```bash
cd editors/vscode
npm ci
npm run compile      # or: npm run watch
```

The extension looks for `hurl-tools` in `editors/vscode/bin/`, then on your `PATH`. To
point it at your build, set `"hurl.server.path": "/path/to/target/debug/hurl-tools"` in
the development window's settings.

To build an installable VSIX with the binary inside:

```bash
scripts/package-vsix.sh linux-x64      # or darwin-arm64, win32-x64, ...
# writes editors/vscode/hurl-linux-x64-<version>.vsix
```

Install it with **Extensions: Install from VSIX...**.

## A static Linux binary

```bash
cargo build --release --target x86_64-unknown-linux-musl -p hurl-tools-cli
```

The release workflow builds every platform; see
[`release.yml`](https://github.com/schroeder247/hurl-tools/blob/main/.github/workflows/release.yml)
and [DISTRIBUTION.md](https://github.com/schroeder247/hurl-tools/blob/main/DISTRIBUTION.md).

## Next

- [Architecture](Architecture): what each crate and folder does.
- [Testing](Testing): what to run before a pull request.
- [CONTRIBUTING.md](https://github.com/schroeder247/hurl-tools/blob/main/CONTRIBUTING.md):
  how pull requests work.
