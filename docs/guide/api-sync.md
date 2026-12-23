# API sync from OpenAPI

If your API has an OpenAPI 3 or Swagger 2 description, you don't need to write requests by
hand. Pull it once to get one ready-to-run request per endpoint, with body schemas that
drive completion and checks. Sync again whenever the API changes: your edits are kept, and
what changed upstream is shown as a problem with quick fixes.

## Pull a description

Run **Hurl: Pull from OpenAPI/Swagger...** from the Command Palette or the Requests view's
menu, or right-click an `openapi` or `swagger` file in the Explorer. Pick a file in the
workspace, a file elsewhere, or a URL.

The sync applies as one edit, so **Undo** reverts all of it.

It writes:

| Where | What |
|---|---|
| `.hurl/generated/<source>/<tag>/<operation>.hurl` | One request per operation, with example bodies |
| `.hurl/schemas/generated/` | Request and response JSON Schemas |
| `.hurl/schemas/operations.json` | An index of every operation |
| `.hurl/sync.lock` | What sync wrote, to detect your edits later |
| `.hurl/settings.json` | The source, under `sync.sources` |

![A generated request, with an example body built from the schema](../images/19-url-pull-result.jpg)

The base URL comes from the description's first server, resolved against the description's
own URL when it is relative. If the project has no `host` yet, sync offers to set it; if
`host` is already taken by another API, the source gets its own, such as
`{{petstore_host}}`. For several APIs, a [project per API](./workspaces.md) keeps each
one's `host` apart.

Commit the generated requests, schemas and `sync.lock` together.

## Sources

Each source lives in `.hurl/settings.json`:

```json
{
  "sync": {
    "sources": [
      { "name": "petstore", "from": "specs/petstore.yaml" },
      { "name": "billing", "from": "https://billing.internal/openapi.json",
        "headers": { "Authorization": "Bearer {{spec_token}}" } },
      { "name": "app", "command": "npm run --silent openapi" }
    ]
  }
}
```

- **`from`**: a file (JSON or YAML) or an `http(s)` URL.
- **`headers`**: for a description behind auth. `{{name}}` reads a secret set with **Hurl:
  Set Secret**, `HURL_SECRET_<name>` in CI, or any variable of the project, such as one in
  `.hurl/.env.local`.
- **`command`**: a command that prints or exports the description, such as your app's own
  OpenAPI generator. Commands only run in trusted folders.

## Sync again

**Hurl: Sync API Schemas** refreshes every source. Local files are rechecked whenever they
change; URLs and commands are only fetched when you sync.

- **Unchanged requests** are updated to match the API.
- **Requests you edited** are never overwritten. When their operation changes upstream,
  Problems shows it with **Compare with Upstream**, **Take Upstream Version** and **Keep My
  Version**.
- **Operations removed upstream** offer **Delete This Request**.

To review each file before writing it, turn on `hurl.sync.previewChanges`: syncs then open
in the Refactor Preview with every change ticked: untick any you want to skip, then Apply.

![A sync in the Refactor Preview](../images/18-url-pull-preview.jpg)

## In CI: catch drift

```bash
hurl-tools sync --check
```

`--check` changes nothing. It exits `1` when requests or schemas would change (and names the
files), and `2` when a description can't be read, so a pipeline can tell drift from an
unreachable server. `--offline` skips URL and command sources.

More commands:

```bash
hurl-tools sync --from https://petstore3.swagger.io/api/v3/openapi.json --save   # add a source
hurl-tools sync                                                                  # refresh all
hurl-tools sync --dry-run                                                        # show the plan
hurl-tools sync --from https://api.internal/openapi.json -H "Authorization: Bearer {{spec_token}}"
```

## Schemas you write yourself

Any `*.schema.json` in `.hurl/schemas/` is used the same way. Say which requests it applies
to with `x-url` (a glob) and, optionally, `x-content-type`:

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "x-url": "**/api/users",
  "type": "object",
  "properties": {
    "name": { "type": "string" },
    "email": { "type": "string", "format": "email" },
    "role": { "enum": ["admin", "user"] }
  },
  "required": ["name", "email"]
}
```

Without `x-url`, the file name is the pattern: `users.schema.json` matches `**/users`.

Turn the whole feature off with `hurl.sync.enabled`.
