# Contributing to hurl-tools

Thanks for your interest! Bug reports, ideas and pull requests are all welcome.
By participating you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

The wiki has the details: [Building from source](https://github.com/schroeder247/hurl-tools/wiki/Building-from-source),
[Architecture](https://github.com/schroeder247/hurl-tools/wiki/Architecture),
[Testing](https://github.com/schroeder247/hurl-tools/wiki/Testing) (including the real-VS Code
suites) and [Writing docs](https://github.com/schroeder247/hurl-tools/wiki/Writing-docs). This
page is the short version.

## Where things live

| Path | What |
|------|------|
| `editors/vscode/` | VS Code extension (TypeScript) |
| `hurl-lsp/` | Language server |
| `hurl-dap/` | Debug adapter |
| `hurl-runner/` | Config-aware runner (profiles, env files, capture cache) |
| `hurl-tools-cli/` | The single `hurl-tools` binary the extension bundles |
| `hurl-embedded/` | The Hurl CLI, vendored from the `hurl` crate (do not edit by hand) |
| `docs/` | The [user guide](https://schroeder247.github.io/hurl-tools/) |
| `wiki/` | The [wiki](https://github.com/schroeder247/hurl-tools/wiki), published from `main`: edit it here, not on github.com |

## Building and testing

You need stable Rust, Node.js 22, and the libxml2 and libcurl development
headers (`libxml2-dev libcurl4-openssl-dev pkg-config` on Debian/Ubuntu;
macOS has them already).

```bash
cargo build                 # all Rust binaries
cargo test --workspace      # Rust tests

cd editors/vscode
npm ci
npm test                    # extension unit tests
```

To try the extension, open `editors/vscode` in VS Code and press F5. The
extension looks for `hurl-tools` on your PATH or in `editors/vscode/bin/`;
`scripts/package-vsix.sh <target>` builds the binary and a VSIX together.

## Pull requests

- Keep each pull request focused on one change, and add or update tests.
- Run `cargo test --workspace` and `npm test` before pushing; CI runs both,
  plus clippy and rustfmt.
- Describe user-visible changes in the pull request so they can go in the
  release notes.
- Changes to `hurl-embedded/src/vendor/` come only from
  `scripts/vendor-hurl-cli.sh`. If Hurl itself needs a fix, please send it
  upstream to [Hurl](https://github.com/Orange-OpenSource/hurl) too.

## License

hurl-tools is licensed under the [Apache License 2.0](LICENSE). Unless you say
otherwise, any contribution you submit is licensed under the same terms, as
described in section 5 of the license, without additional terms or conditions.
