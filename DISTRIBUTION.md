# Distribution

How hurl-tools and the VS Code extension are built, released and published.

## What a release contains

Everything ships as one self-contained binary, `hurl-tools` (runner, embedded Hurl,
language server, debug adapter, MCP server), built once per platform by
`.github/workflows/vscode.yml` and used twice:

| File | What it is |
|---|---|
| `hurl-<platform>-<version>.vsix` | The VS Code extension with `hurl-tools` bundled |
| `hurl-tools-<version>-<platform>.tar.gz` (`.zip` on Windows) | The CLI: `hurl-tools`, plus `hurl-lsp`, `hurl-dap` and `hurl-runner` launchers for editors that look those up on PATH (Helix and other LSP/DAP clients) |
| `hurl-tools.cdx.json`, `vscode-extension.cdx.json` | CycloneDX SBOMs of the binary and the extension |
| `SHA256SUMS` | Checksums of all of the above |

Platforms: `linux-x64` and `linux-arm64` (glibc 2.28+, OpenSSL, curl and libxml2 linked in),
`alpine-x64` (musl, best effort), `darwin-x64`, `darwin-arm64`, `win32-x64`.

Every VSIX and archive has a signed [build provenance attestation](https://docs.github.com/actions/security-for-github-actions/using-artifact-attestations),
and each CLI archive an SBOM attestation:

```bash
gh attestation verify hurl-linux-x64-0.2.1.vsix -R schroeder247/hurl-tools
sha256sum -c SHA256SUMS --ignore-missing
```

The binaries are not code-signed: macOS Gatekeeper and Windows SmartScreen may warn about a
downloaded archive (not about the copy inside a VSIX, which VS Code installs).

## Installing the CLI

```bash
curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash
# a given version, elsewhere:
curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/v0.2.1/scripts/install.sh \
  | HURL_TOOLS_VERSION=0.2.1 HURL_TOOLS_INSTALL_DIR=/usr/local/bin bash
```

With no version it takes the newest release, pre-releases included (set `GITHUB_TOKEN` on
a CI runner that hits GitHub's anonymous rate limit). It checks the archive against
`SHA256SUMS` and installs into `~/.local/bin`. **Hurl: Add CI Workflow...** in VS Code
writes the pinned form, with the extension's own version.

## Versions

`Cargo.toml` (workspace) and `editors/vscode/package.json` carry the same version,
`major.minor.patch` only (the Marketplace allows nothing else). Every **0.x** version is a
**pre-release**. From 1.0 on, following VS Code's convention, an odd minor (1.1.x, 1.3.x) is a
pre-release and an even minor a release (`scripts/is-prerelease.sh` decides). For a pre-release,
the VSIX is packaged with `--pre-release`, the GitHub release is marked pre-release, and the
stores list it under "Switch to Pre-Release Version".

## Cutting a release

1. Set the version in `Cargo.toml`, `editors/vscode/package.json` and
   `editors/agent-plugin/.claude-plugin/plugin.json`, run `cargo check`
   (updates `Cargo.lock`) and `npm install --package-lock-only` in `editors/vscode`.
2. In `editors/vscode/CHANGELOG.md`, rename `[Unreleased]` to `[<version>] - <date>`. Its
   text becomes the release notes.
3. Merge, then either tag `main` (`git tag v<version> && git push origin v<version>`) or
   run Actions > Release > Run workflow on `main` with **release** ticked, which tags the
   commit itself.

`.github/workflows/release.yml` then checks the tag matches both versions, runs the whole
extension pipeline (unit and integration tests on Linux, macOS and Windows, the Linux
distribution checks), packs the CLI archives, attests everything, creates the GitHub
release, and publishes to the stores if they are set up.

**Dry run:** Actions > Release > Run workflow, on any branch. It builds and checks
everything and uploads the release's files as the `release` artifact, without attesting,
tagging or publishing.

## Publishing to the stores (one-time setup)

Store publishing runs only when the repository variable `PUBLISH_STORES` is `true`.

### Visual Studio Marketplace

Azure DevOps personal access tokens no longer work for the Marketplace (December 2026), so
the workflow signs in with Microsoft Entra ID through GitHub's OIDC token: no secret is
stored.

1. Create the publisher `schroeder247` at <https://marketplace.visualstudio.com/manage>
   (the `publisher` in `package.json`).
2. In the [Azure portal](https://portal.azure.com), create a **user-assigned managed
   identity** (any resource group; it needs no Azure roles). Under **Federated
   credentials**, add one for *GitHub Actions*: organization `schroeder247`, repository
   `hurl-tools`, entity **Environment**, name `marketplace`. The subject is
   `repo:schroeder247/hurl-tools:environment:marketplace`.
3. In the repository's settings, create the environments `marketplace` and `open-vsx`
   (optionally with yourself as required reviewer, so each publish waits for a click), and
   the repository **variables** `AZURE_CLIENT_ID` (the identity's client ID) and
   `AZURE_TENANT_ID` (your directory's tenant ID).
4. Run Actions > Release > Run workflow once. The **Marketplace identity (setup)** job
   prints an ID: add it as a member of the publisher, role **Contributor**, at
   <https://marketplace.visualstudio.com/manage/publishers/schroeder247>.

### Open VSX

1. Sign in at <https://open-vsx.org> with GitHub, link an Eclipse Foundation account and
   sign the Publisher Agreement (Settings > Profile).
2. Create an access token (Settings > Access Tokens) and save it as the secret `OVSX_PAT`
   of the `open-vsx` environment.
3. Create the namespace once: `npx ovsx create-namespace schroeder247 -p <token>`.

Then set the variable `PUBLISH_STORES` to `true`. The next tag publishes; to publish a
release that already exists, re-run its Release workflow run.

## Building from source

See the wiki's [Building from source](https://github.com/schroeder247/hurl-tools/wiki/Building-from-source).
`scripts/package-vsix.sh <platform>` builds a VSIX for the machine it runs on, and
`scripts/package-cli.sh` packs CLI archives from built binaries.

The Homebrew formula and AUR `PKGBUILD` in `packaging/` are drafts: neither is published yet.
