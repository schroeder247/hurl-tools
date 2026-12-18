# Security and enterprise use

Hurl for VS Code is designed to be safe to roll out across a team or company: it sends
nothing anywhere except the requests you run, works offline, and respects VS Code's trust
and proxy settings.

## Privacy

- **No telemetry.** The extension collects and sends nothing.
- **Offline.** Everything runs from the bundled `hurl-tools` binary. Nothing is downloaded at
  install or run time. API sync fetches a description URL only when you pull or sync it.
- **Secrets stay local.** Values live in the OS keychain (or `HURL_SECRET_*` in CI), never
  in the repo, and are masked as `***` in responses, logs, reports, traces and history.
  Auth tokens are cached in private files under `.hurl/cache/auth/`, never committed, and
  masked the same way.

## Workspace Trust

A `.hurl` file can send local files to any server, so running is gated on trust. In
Restricted Mode you can still open, edit, complete and lint `.hurl` files, but requests,
tests, notebooks, scripts, API sync commands and the debugger only run once you trust the
folder. `hurl.server.path` is ignored in untrusted folders.

## AI agents

Agents reach your projects only through `hurl-tools mcp`, which limits runs to the
project's hosts, asks before requests that change data, and hides secrets. It is not offered
in Restricted Mode. See [AI agents](./agents.md).

## Script sandbox

Hook scripts run on V8 inside the binary, with no file system, network or process access.
They can import only other files in `.hurl/scripts/`, and each call has a time limit. See
[What scripts can't do](./scripts.md#what-scripts-can-t-do).

## Proxies and certificates

- Runs use VS Code's `http.proxy` and `http.noProxy`, unless `HTTPS_PROXY` and `NO_PROXY`
  are already set in the environment.
- For a corporate CA, set `"http": { "cacert": "path/to/ca.pem" }` in `.hurl/settings.json`.
- For client certificates (mTLS), add `certificate` to the project's `auth`, with the key in
  the keychain. See [Auth](./auth.md#methods).

## Remote development

The extension runs where your files are, so Remote SSH, WSL, Dev Containers and Codespaces
use the binary for that machine. The Linux binary needs glibc 2.28 or later (Ubuntu 20.04,
Debian 11, RHEL 8 and newer); Alpine has its own build.

## Verifiable releases

Each GitHub release carries the VSIXs, CycloneDX SBOMs for the binary and the extension,
SHA-256 checksums, and signed build provenance. Verify a download with:

```bash
gh attestation verify hurl-*.vsix -R schroeder247/hurl-tools
```

## Reporting a vulnerability

See [SECURITY.md](https://github.com/schroeder247/hurl-tools/blob/main/SECURITY.md).
