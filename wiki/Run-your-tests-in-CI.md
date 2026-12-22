**About 10 minutes.** You'll run a project's requests as tests on every push, with secrets
from your CI's settings and a report your CI can show. The example is GitHub Actions; GitLab
CI and npm scripts work the same way.

**You need:** a Hurl project in a Git repository, such as the one from
[Your first API tests](Your-first-API-tests).

> **Before the first release:** the generated workflow installs `hurl-tools` with the
> install script, which downloads it from the repository's
> [Releases](https://github.com/schroeder247/hurl-tools/releases). Until the first release is
> published, build it instead: see [Building from source](Building-from-source).

## 1. Make sure the terminal run works

CI runs `hurl-tools run` with no file names. That runs the files that `files.patterns` in
`.hurl/settings.json` lists:

```json
"files": { "patterns": ["**/*.hurl"] }
```

Files whose name starts with `_` are helpers and are left out. Try it in VS Code's
terminal, in the project folder (the bundled `hurl-tools` is on its `PATH`):

```bash
hurl-tools run
echo $?        # 0 when every request passed
```

## 2. Generate the workflow

Run **Hurl: Add CI Workflow...** (Command Palette, or the **+** Add menu at the top of the
Hurl sidebar), pick the project, and choose **GitHub Actions workflow**. It writes
`.github/workflows/api-tests-<project>.yml`, and adds `files.patterns` if the project had
none:

```yaml
name: API tests (gitlab-tests)

on:
  push:
  pull_request:

jobs:
  hurl:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: Install hurl-tools
        run: curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash && echo "$HOME/.local/bin" >> "$GITHUB_PATH"
      - name: Run the requests as tests
        working-directory: gitlab-tests
        run: hurl-tools run
```

Commit it and push. The job fails when any request or assert fails, and the log shows the
line, the expected value and the actual one.

## 3. Add secrets

On your machine, secrets live in the OS keychain (**Hurl: Set Secret**). In CI they come
from environment variables named `HURL_SECRET_<name>`. The project lists the names it needs
in `.hurl/settings.json`:

```json
"variables": { "requiredSecrets": ["gitlab_token"] }
```

If the project lists secrets, **Add CI Workflow** writes the `env:` block for you. Otherwise,
add it to the run step:

```yaml
      - name: Run the requests as tests
        working-directory: gitlab-tests
        env:
          HURL_SECRET_gitlab_token: ${{ secrets.GITLAB_TOKEN }}
        run: hurl-tools run
```

Then add `GITLAB_TOKEN` under the repository's **Settings > Secrets and variables > Actions**.
Secret values are masked as `***` everywhere `hurl-tools` prints, including `-v` output and
traces. A missing secret is a warning that names it, and any request that uses it fails with
"Undefined variable".

## 4. Pick the environment

CI usually tests one environment. Give it a profile in `.hurl/settings.json`:

```json
"profiles": {
  "ci": { "variables": { "host": "https://staging.example.com" }, "retry": 2 }
}
```

and run `hurl-tools run --profile ci`. Any variable can also be set for one run, with
`--variable host=https://...` or a `HURL_VARIABLE_host` environment variable.

## 5. Publish a report

```yaml
      - name: Run the requests as tests
        working-directory: gitlab-tests
        run: hurl-tools run --profile ci -f junit -o results.xml
      - name: Keep the report
        if: always()
        uses: actions/upload-artifact@v4
        with:
          name: api-test-results
          path: gitlab-tests/results.xml
```

`-f html -o report` writes an HTML report folder instead, and `-f tap` a TAP file. A JUnit
file that already exists gets the new results added to it, so start from a clean checkout
(as CI does) or delete it first.

## 6. Check the configuration too

Two more commands are worth a step each:

| Step | Command | Fails when |
|---|---|---|
| Configuration and syntax | `hurl-tools check` | `.hurl/` files have errors, such as an unknown setting, or a `.hurl` file doesn't parse |
| API drift | `hurl-tools sync --check` | The OpenAPI description changed since the last sync |

## Testing your own app

When the API is the app in this repository, the job starts it first, waits until it answers,
and runs the requests against it. For a Node app whose project was created with
`hurl-tools init`, with `host` in its `dev` profile set to `http://localhost:3000`:

```yaml
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with:
          node-version: 22
      - run: npm ci
      - name: Start the app
        run: npm start > app.log 2>&1 &
      - name: Wait until it answers
        run: curl -s -o /dev/null --retry 30 --retry-delay 1 --retry-connrefused http://localhost:3000/
      - name: Install hurl-tools
        run: curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash && echo "$HOME/.local/bin" >> "$GITHUB_PATH"
      - name: Run the requests as tests
        working-directory: api-tests
        run: hurl-tools run --profile dev
      - name: Show the app's log
        if: failure()
        run: cat app.log
```

- **Wait for the port**, not a fixed `sleep`: `--retry-connrefused` retries until the
  server listens, and fails the step after 30 tries if it never does.
- **Point the requests at the app** with a profile (`--profile dev`), or put
  `host=http://localhost:3000` in `.hurl/.env` if that is the only place it runs.
- **Keep the app's log** and print it when the job fails: a 500 in the Hurl output usually
  needs the server's side of the story.
- The job ends and the runner stops the app with it, so there's nothing to clean up. With
  Docker Compose, start with `docker compose up -d --wait` instead, which waits for the
  services' health checks.

## GitLab CI and npm

The same command offers **GitLab CI job** (appended to `.gitlab-ci.yml`, with the secrets to
add listed in a comment) and, when the project sits in a Node app, an npm script `test:api`
that runs `hurl-tools run`.

## Next

- Every CLI option, the trace and log levels: [CLI and CI](https://schroeder247.github.io/hurl-tools/guide/cli-ci)
  in the guide.
- Tokens that need a login or OAuth: [Auth](https://schroeder247.github.io/hurl-tools/guide/auth#in-a-terminal-and-ci).
- [Recipes](Recipes) for retries on flaky services and environment guards.
