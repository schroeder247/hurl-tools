Welcome to the **hurl-tools** wiki. This is the place to *learn* Hurl Tools, in VS Code or Neovim: pick a
path below, follow a tutorial end to end, or grab a recipe for the job in front of you.

| Looking for... | Go to |
|---|---|
| What it is, and how to install it | The [README](https://github.com/schroeder247/hurl-tools#readme) |
| Every page in order, from basic to advanced | The [learning path](https://schroeder247.github.io/hurl-tools/guide/learning-path) |
| Every feature, command and setting, with search | The [user guide](https://schroeder247.github.io/hurl-tools/) |
| Step-by-step learning, recipes, answers, contributing | This wiki |

## Pick a path

### 🚀 I'm new to Hurl

1. [Your first API tests](Your-first-API-tests): a real public API, from an empty folder to
   a passing test run. About 10 minutes.
2. [Hurl from basic to advanced](https://schroeder247.github.io/hurl-tools/guide/hurl-language):
   what you can write in a `.hurl` file. Requests, captures and asserts cover most of it.
3. [Requests and responses](https://schroeder247.github.io/hurl-tools/guide/requests) in the
   guide, for every way to send and read results.
4. Keep the [FAQ](FAQ) handy.

### ⌨️ I use Neovim

1. Install the plugin and run `:Tutor hurl`, or follow
   [Your first request in Neovim](https://schroeder247.github.io/hurl-tools/neovim/first-request).
2. [Running, moving and editing](https://schroeder247.github.io/hurl-tools/neovim/running):
   text objects, folds, the quickfix list and completion.
3. `:help hurl-tutorial` goes on to profiles, scripts, debugging and CI.

### 🔁 I'm coming from Postman, Insomnia or REST Client

1. [Coming from other tools](Coming-from-other-tools): how your collections, environments
   and scripts map over.
2. [Paste cURL as Hurl](Recipes#bring-in-a-request-from-curl-or-the-browser) to bring requests
   across one at a time.
3. [Your first API tests](Your-first-API-tests), to see the whole loop once.

### 🏢 I'm setting up a team project

1. [Workspaces, projects and profiles](https://schroeder247.github.io/hurl-tools/guide/workspaces):
   one repo, many APIs, shared settings.
2. [Variables and secrets](https://schroeder247.github.io/hurl-tools/guide/variables) and
   [Auth](https://schroeder247.github.io/hurl-tools/guide/auth): tokens stay out of git.
3. [Run your tests in CI](Run-your-tests-in-CI).
4. [API sync from OpenAPI](https://schroeder247.github.io/hurl-tools/guide/api-sync), if you
   have a spec.

### 🧩 I want to automate flows with scripts

1. [A CRUD flow with scripts](A-CRUD-flow-with-scripts): create, update and delete against a
   live API, with hooks, retries and skips.
2. [Recipes](Recipes): paging, polling, retries, signing, test data, and more.
3. [Scripts and hooks](https://schroeder247.github.io/hurl-tools/guide/scripts) and
   [Loops, retries and skips](https://schroeder247.github.io/hurl-tools/guide/control-flow)
   for the full API.

### 🛠️ I want to contribute

1. [Building from source](Building-from-source)
2. [Architecture](Architecture): how the extension, the binary and Hurl fit together.
3. [Testing](Testing): unit tests, the real-VS Code suites and screenshots.
4. [Writing docs](Writing-docs): the README, the guide and this wiki.

## Also here

- [Recipes](Recipes): short, tested answers to "how do I...".
- [FAQ](FAQ): quick answers, with a link to the details.
- [Other editors](Other-editors): Neovim, other editors, and the CLI on its own.

> This wiki is kept in the repository's [`wiki/`](https://github.com/schroeder247/hurl-tools/tree/main/wiki)
> folder and published on every merge to `main`. To fix a page, open a pull request there:
> edits made on github.com would be overwritten.
