# Cheat sheet

## Keys (Mac: `Cmd`)

| | |
|---|---|
| `Ctrl+Enter` | send request at cursor |
| `Ctrl+Alt+Enter` | run file |
| `Ctrl+Shift+Enter` | run file, verbose |
| `Ctrl+Space` | complete anything |
| `F5` | debug the file |

## Hurl in one request

```hurl
# @name login
POST {{host}}/login
Content-Type: application/json
{ "user": "ada" }
HTTP 200
[Captures]
token: jsonpath "$.token"
[Asserts]
jsonpath "$.ok" == true
```

## Where things are

| | |
|---|---|
| Hurl sidebar | requests, variables, scripts, responses |
| Testing view | run and see results |
| Status bar | profile picker |
| Problems | failed asserts, config errors |
| **Hurl: Show Request Log** | what was sent |
| `Hurl:` in the palette | every command |

Right-click a request or file for **Pipeline**, **Notebook**,
**Copy as cURL** and more.
