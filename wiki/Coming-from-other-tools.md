If you know another API client, you already know most of this. The big difference is where
things live: here, every request is plain text in your repository, reviewed and versioned
with your code, and the same files run in CI without an export step.

## From Postman, Insomnia or Thunder Client

| You know | Here it's | Notes |
|---|---|---|
| Workspace | A [workspace](https://schroeder247.github.io/hurl-tools/guide/workspaces): a folder with a `.hurl/` | Nested folders inherit its settings |
| Collection | A project: a folder of `.hurl` files with its own `.hurl/` | Many projects can share one repo |
| Folder | A folder, or one `.hurl` file with several requests | Requests in a file run in order |
| Request | A request in a `.hurl` file | Or use the [request form](https://schroeder247.github.io/hurl-tools/guide/request-form) |
| Environment | A [profile](https://schroeder247.github.io/hurl-tools/guide/workspaces) in `.hurl/settings.json` | Switch it in the status bar |
| Environment variable | A variable in `.hurl/.env` or `settings.json` | `{{name}}`, same as you're used to |
| Secret / vault | A secret in the OS keychain | `HURL_SECRET_<name>` in CI |
| Collection auth | The `auth` block in settings | [Auth](https://schroeder247.github.io/hurl-tools/guide/auth) |
| Pre-request script | `# @before script.js` | [Scripts](https://schroeder247.github.io/hurl-tools/guide/scripts) |
| Tests tab | `[Asserts]`, or `# @after script.js` with `test()` | Asserts cover most checks without code |
| `pm.environment.set` | `[Captures]`, or `vars.set()` in a script | |
| `setNextRequest` | `hurl.run()`, `skip()`, `retry()` | [Loops, retries and skips](https://schroeder247.github.io/hurl-tools/guide/control-flow) |
| Collection Runner | The Testing view, or **Run file** | |
| Newman / CLI | `hurl-tools run` | [Run your tests in CI](Run-your-tests-in-CI) |
| History | Run history, with diffs between runs | |
| Import from OpenAPI | [API sync](https://schroeder247.github.io/hurl-tools/guide/api-sync) | Re-syncs keep your edits |

**Moving requests over.** There's no collection importer. In your current tool, use
**Copy as cURL** (or **Generate code > cURL**) on a request, then
[**Hurl: Paste cURL as Hurl**](Recipes#bring-in-a-request-from-curl-or-the-browser) in a
`.hurl` file. If the API has an OpenAPI description, [API sync](https://schroeder247.github.io/hurl-tools/guide/api-sync)
writes one request per endpoint for you, which is usually faster.

**Moving scripts over.** Scripts are JavaScript with a similar shape: `request`,
`response`, `vars`, `test()` and `expect`. They run in a sandbox with no network, files or
npm packages, so calls to other endpoints become `.hurl` files run with `hurl.run()`. See
[A CRUD flow with scripts](A-CRUD-flow-with-scripts).

## From REST Client (`.http` files)

| You know | Here it's |
|---|---|
| `###` between requests | No separator: each request starts at its method line |
| `@host = ...` file variables | `.hurl/.env`, `settings.json` or a profile, shared by every file |
| `# @name login` and `{{login.response.body.$.token}}` | `[Captures]` (`token: jsonpath "$.token"`), then `{{token}}` |
| `{{$guid}}`, `{{$datetime}}` | `{{newUuid}}`, `{{newDate}}` |
| `.env` / `rest-client.environmentVariables` | Profiles |
| Reading the response | The same, plus asserts that make each request a test |

The syntax is close enough that converting a file by hand takes minutes. Check the
[Hurl file format](https://hurl.dev/docs/hurl-file.html) for the details.

## From `curl` and shell scripts

Each `curl` call is one request; paste it with **Paste cURL as Hurl** or convert a file of
them with `hurl-tools import curl commands.txt`. What a shell script did with `jq` and `if`
becomes `[Captures]`, `[Asserts]`, and, when needed, a short script.

## From plain Hurl

Nothing to convert: `.hurl` files stay plain Hurl, and the `# @before`-style lines are
comments that `hurl` ignores. What you gain is the editor, projects and profiles, secrets
from the keychain, scripts, Test Explorer and history. `hurl-tools hurl ...` is the
embedded Hurl CLI if you still want to call it directly.

## What's different on purpose

- **Text first.** There's no database or cloud sync: Git is how you share and review.
- **No account, no telemetry.** Nothing leaves your machine except the requests you send.
- **Same run everywhere.** The editor, the Testing view and CI all use one binary, so a pass
  in the editor is a pass in CI.
