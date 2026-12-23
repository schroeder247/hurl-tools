# Security policy

## Supported versions

Only the latest release of the hurl-tools binaries and of the VS Code extension
receives security fixes.

## Reporting a vulnerability

Please do not open a public issue for security problems.

Report it privately through GitHub:
[Report a vulnerability](https://github.com/schroeder247/hurl-tools/security/advisories/new).
Include the affected component (VS Code extension, `hurl-tools`, LSP, DAP or
runner), the version, and steps to reproduce.

You can expect an acknowledgement within a few days. Once a fix is ready, a
release goes out and the advisory is published with credit to you, unless you
prefer to stay anonymous.

## Scope

hurl-tools runs `.hurl` files, which send real HTTP requests, and reads
`.hurl/` configuration and `.env` files from the workspace. Issues such as
secrets leaking into logs, caches (`.hurl/.env.cache*`) or reports, or a
workspace running code without the user's consent, are in scope.

Vulnerabilities in Hurl itself (request execution, parsing, libcurl) should be
reported upstream to the [Hurl project](https://github.com/Orange-OpenSource/hurl/security).
