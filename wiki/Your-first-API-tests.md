**About 10 minutes.** You'll go from an empty folder to a small test suite against a real,
public API: GitLab's REST API, which needs no account for public projects. You'll send
requests, chain one into the next, break a test on purpose, and run everything from the
Testing view and the terminal.

**You need:** VS Code with the extension installed (see the
[README](https://github.com/schroeder247/hurl-tools#install)). Nothing else: Hurl itself is
bundled. In Neovim, do the same steps with `:Tutor hurl`, or follow
[Your first request in Neovim](https://schroeder247.github.io/hurl-tools/neovim/first-request).

## 1. Create the project

1. Make an empty folder, for example `gitlab-tests`, and open it in VS Code.
2. Run **Hurl: Create Hurl Project...** from the Command Palette
   (<kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd>) and pick **This folder**.
3. For the base URL, enter `https://gitlab.com/api/v4`.

You now have a `.hurl/` folder (the project's settings, committed with your tests) and an
`example.hurl` written for a different demo API. Delete `example.hurl`.

> **What just happened?** The base URL became a variable called `host`, set in
> `.hurl/.env`. Every request can use it as `{{host}}`, and a profile can change it
> later. More in [Variables and secrets](https://schroeder247.github.io/hurl-tools/guide/variables).

## 2. Send your first request

Create `project.hurl` with one request:

```hurl
GET {{host}}/projects/gitlab-org%2Fgitlab
HTTP 200
```

Put the cursor on the `GET` line and press <kbd>Ctrl</kbd>+<kbd>Enter</kbd>
(<kbd>Cmd</kbd>+<kbd>Enter</kbd> on a Mac), or click **Send** above it. The response opens
beside the file: status, timings, headers, and the JSON body as a tree you can fold.

`HTTP 200` is already a test: if GitLab answers anything else, the request fails.

## 3. Check what came back

Add asserts under the status line. In the response viewer, you can also right-click a value
and choose **Add Assert for This Value** to have one written for you.

```hurl
GET {{host}}/projects/gitlab-org%2Fgitlab
HTTP 200
[Asserts]
jsonpath "$.name" == "GitLab"
jsonpath "$.visibility" == "public"
```

Send it again. When every assert passes, the request line gets a green ✓ in the gutter. A
failing assert is underlined on its own line, with the expected and actual values in the
hover and in the **Problems** panel.

## 4. Chain a second request

Real flows pass data along: log in and use the token, create a thing and read it back.
Capture the project's numeric `id`, then use it in the next request:

```hurl
# Look up a project by its path, then use its id.
GET {{host}}/projects/gitlab-org%2Fgitlab
HTTP 200
[Captures]
project_id: jsonpath "$.id"
[Asserts]
jsonpath "$.name" == "GitLab"
jsonpath "$.visibility" == "public"

# The five newest tags. GitLab pages with headers.
GET {{host}}/projects/{{project_id}}/repository/tags
[Query]
per_page: 5
HTTP 200
[Asserts]
jsonpath "$" count == 5
jsonpath "$[0].name" startsWith "v"
header "X-Next-Page" == "2"
```

Send the second request on its own: it still works, because the extension remembers
`project_id` from the last time the first request ran. Hover `{{project_id}}` to see its
value and where it came from.

Run the whole file with **Run file (2 requests)** at the top of it
(<kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>Alt</kbd>/<kbd>Option</kbd>+<kbd>Enter</kbd>).

## 5. Break it on purpose

Change `== "GitLab"` to `== "GitHub"` and run the file again. You get:

- a red mark on the failing line, with the actual and expected values;
- the failure in the **Problems** panel, which takes you to the line;
- a failed test in the **Testing** view.

Change it back. This is the loop you'll use every day: edit, send, read, assert.

## 6. Run it as a test suite

Open the **Testing** view (the flask icon). `project.hurl` is there, with each request under
it. Click ▶ at the top to run everything; failures show inline, the same as in the editor.

The same files run in a terminal, which is what CI does. **Hurl: Run File in Terminal
(Verbose)** (<kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd>) runs this
file in VS Code's terminal, with every request and response printed. You can also type
the command yourself: VS Code's terminal already has the bundled `hurl-tools` on its
`PATH`.

```bash
hurl-tools run project.hurl
```

It prints the last response. A failing assert prints the line and both values and exits
with a non-zero code. `hurl-tools run -f junit -o results.xml project.hurl` writes a JUnit
report too.

## 7. Point it somewhere else with a profile

Open `.hurl/settings.json`. The project came with two example profiles, `dev` and `staging`,
each overriding `host`. If you have a self-hosted GitLab, change one to it:

```json
"profiles": {
  "self-hosted": { "variables": { "host": "https://gitlab.example.com/api/v4" } }
}
```

Pick the profile from the status bar (bottom left, next to the Hurl icon), and every request
goes there. In a terminal: `hurl-tools run -p self-hosted project.hurl`.

## What you learned

- A `.hurl` file is a list of requests, each followed by what you expect back.
- `[Captures]` pass values to later requests; `[Asserts]` turn requests into tests.
- The same files run from the editor, the Testing view and the terminal.

## Next

- [A CRUD flow with scripts](A-CRUD-flow-with-scripts): create, change and delete data, with
  hooks for the parts plain Hurl can't express.
- [Run your tests in CI](Run-your-tests-in-CI).
- Every way to send and read a request: [Requests](https://schroeder247.github.io/hurl-tools/guide/requests)
  and [Responses](https://schroeder247.github.io/hurl-tools/guide/responses) in the guide.
- Every assert and filter Hurl has: [Hurl's asserts](https://hurl.dev/docs/asserting-response.html).
