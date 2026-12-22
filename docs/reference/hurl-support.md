# Hurl support

The extension embeds Hurl **8.1.0** (the `hurl` and `hurl_core` crates and the Hurl command
line), so a file runs exactly as `hurl` 8.1.0 runs it. This page lists how the editor covers
each part of the [Hurl file format](https://hurl.dev/docs/hurl-file.html) and
[command line](https://hurl.dev/docs/manual.html).

Completion, hover and highlighting come from one catalog,
[`hurl_spec.rs`](https://github.com/schroeder247/hurl-tools/blob/main/hurl-lsp/src/hurl_spec.rs),
generated from the Hurl 8.1.0 manual by `scripts/gen-hurl-spec.py`. A test parses every entry
with Hurl's own parser, so the editor never offers a keyword Hurl would refuse.

## File format

| Hurl | Highlighting | Completion | Hover | Problems | Run and view |
|---|---|---|---|---|---|
| Requests: any method, URL, headers | ✓ | methods, headers, header values, URLs from the file | status codes | Hurl's parser | ✓ |
| `HTTP`, `HTTP/1.0` … `HTTP/3`, `HTTP *` | ✓ | versions, status codes | status codes | ✓ | ✓ |
| `[Query]` `[Form]` `[Multipart]` `[Cookies]` `[BasicAuth]` (and long names) | ✓ | names, schema fields | ✓ | schema checks, missing files | ✓ |
| `[Options]`: all 48 options | ✓, unknown keys marked | names, typed values | ✓ (with CLI flag) | Hurl's parser | ✓ |
| `[Captures]`, `redact` | ✓ | queries, filters, `redact` | ✓ | ✓ | captured values in Variables, debugger |
| `[Asserts]`: 18 queries, 33 filters, 26 predicates, `not` | ✓ | by position in the line | ✓ | Hurl's parser, last run's failures | pass/fail per line |
| JSON, XML, GraphQL, ```` ``` ```` multiline (`json`, `xml`, `graphql`, `base64`, `hex`, `raw`) bodies | ✓ (embedded) | JSON from schemas | multiline types | JSON/XML syntax, JSON Schema | ✓ |
| `` `oneline` ``, `base64,…;`, `hex,…;`, `file,…;` | ✓ | file paths | file preview | missing files | ✓ |
| Templates `{{ name }}`, `newUuid`, `newDate` | ✓ | variables, functions | value and source; functions | undefined variables | ✓ |
| Comments | ✓, plus `# @name`, `# @before`… directives | | | | |
| Older filter names `decode`, `format` | ✓ | marked deprecated | points to `charsetDecode`, `dateFormat` | hint + quick fix | ✓ |

`variables-file` appears in Hurl's grammar but the 8.1.0 parser refuses it in `[Options]`, so
it's not offered; use `variables.files` in settings.json. `getEnv` is a Hurl 9 function.

## Command line options

Every Hurl 8.1.0 option has a key in [`.hurl/settings.json`](./settings-json.md), applied to
every run from the editor, Test Explorer, the debugger and `hurl-tools run`. A test runs the
generated command line through the embedded Hurl parser, so a key can't send a flag Hurl
doesn't know.

| Hurl option | settings.json |
|---|---|
| `--aws-sigv4`, `--cacert`, `--cert`, `--key`, `--compressed`, `--connect-timeout`, `--connect-to`, `--digest`, `--header`, `--http1.0/1.1/2/3`, `--http2-prior-knowledge`, `--insecure`, `--ipv4/6`, `--limit-rate`, `--location`, `--location-trusted`, `--max-filesize`, `--max-redirs`, `--max-time`, `--negotiate`, `--no-header`, `--noproxy`, `--ntlm`, `--path-as-is`, `--pinnedpubkey`, `--proxy`, `--proxy-header`, `--resolve`, `--ssl-no-revoke`, `--tls-min`, `--tls-max`, `--unix-socket`, `--user`, `--user-agent` | `http.*` |
| `--color`, `--curl`, `--error-format`, `--fail-with-body`, `--include`, `--json`, `--no-output`, `--no-pretty`, `--output`, `--pretty`, `--progress-bar`, `--verbose`, `--verbosity`, `--very-verbose` | `output.*` |
| `--continue-on-error`, `--delay`, `--from-entry`, `--to-entry`, `--jobs`, `--no-assert`, `--no-jsonpath-coercion`, `--parallel`, `--repeat`, `--retry`, `--retry-interval`, `--test` | `run.*` |
| `--variable`, `--variables-file`, `--secret`, `--secrets-file` | `variables.*`, `.env` files, the keychain |
| `--report-html`, `--report-json`, `--report-junit`, `--report-tap` | `reports.*` |
| `--cookie`, `--cookie-jar`, `--no-cookie-store` | `cookies.*` (and the project's jar) |
| `--file-root`, `--glob` | `files.root`, `files.patterns` |
| `--netrc`, `--netrc-file`, `--netrc-optional` | `netrc.*` |

Like `hurl`, runs also read Hurl's own configuration: `HURL_*` environment variables (for
example `HURL_INSECURE=true`), `HURL_VARIABLE_<name>` and `HURL_SECRET_<name>`, and the
config file `~/.config/hurl/config` (or `$XDG_CONFIG_HOME/hurl/config`). Other `HURL_` names
are not variables: `{{INSECURE}}` does not come from `HURL_INSECURE`.

## Tools around Hurl

| Hurl tool | In the extension |
|---|---|
| `hurl --curl` | **Copy as cURL** (CodeLens, editor and Test Explorer menus) |
| `hurlfmt --in curl` | **Hurl: Paste cURL as Hurl**, `hurl-tools import curl` (own converter, which also reads PowerShell and cmd.exe quoting, forms and uploads) |
| `hurlfmt` (format, `--check`) | Format Document, with the embedded hurlfmt |
| `hurlfmt --out json`, `--out html` | **Hurl: Export File as JSON / HTML**, `hurl-tools export json\|html` |
| HTML report's redirects and certificate | Response viewer's **Redirects** and **TLS** tabs |
| `hurl --test` reports (HTML, JSON, JUnit, TAP) | `reports.*`, Test Explorer, Add CI Workflow |
| `hurl` itself | `hurl-tools hurl …`, the same Hurl 8.1.0 |
