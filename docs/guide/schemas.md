# Schemas in the editor

Schemas tell the editor what a request should send. Put JSON Schemas in
`.hurl/schemas/request/` (or let **Hurl: Pull from OpenAPI/Swagger…** write them to
`.hurl/schemas/generated/`, see [API sync](./api-sync.md)), and they drive every place you write a request body.

## Matching a schema to a request

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "x-url": "**/users",
  "x-method": "POST",
  "x-content-type": "multipart/form-data",
  "type": "object",
  "required": ["name", "email"],
  "properties": {
    "name": { "type": "string" },
    "email": { "type": "string", "format": "email" },
    "role": { "enum": ["admin", "user", "viewer"] },
    "avatar": { "type": "string", "format": "binary" }
  }
}
```

- `x-url` is a glob on the request URL (`**/users/*`). Without it, the file name is used.
- `x-method` limits it to one method.
- `x-content-type` picks the body: `application/json` (the default),
  `application/x-www-form-urlencoded` for `[Form]`, `multipart/form-data` for `[Multipart]`.
- In multipart, a `format: binary` (or `contentMediaType`) property is a file upload.

## Where schemas show up

| Where | What you get |
|---|---|
| Typing `{` for a JSON body | The whole body as a snippet; **Tab** steps through the fields |
| Inside a JSON body | Completion for the keys not written yet, enum choices as a pick list |
| `[Form]` / `[Multipart]` / `[Query]` | Completion for field names, and `file,` for uploads |
| Problems panel | Missing required fields, wrong types, unknown fields, missing upload files |
| Request form | Types, descriptions, required marks, drop-downs and "+ field" chips |
| [Request form](./request-form.md), no body yet | **Insert JSON body**, the same snippet as typing `{` |

## Snippet defaults

Snippets fill each field with the schema's `example` or `default`, else a value for its
format (`user@example.com` for `email`, `https://example.com` for `uri`), else one for its
type (`""`, `0`, `true`). Enums start on their first value and offer the rest as choices.
