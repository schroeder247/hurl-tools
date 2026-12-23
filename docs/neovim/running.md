# Running, moving and editing

Requests behave like any other text in Neovim: motions, text objects, folds, the location list
and the quickfix list all know about them.

## What to run

| Run | Key | Command |
|---|---|---|
| The request under the cursor | `<CR>` or `<LocalLeader>s` | `:Hurl send` |
| The selected requests | `<CR>` in Visual mode | `:'<,'>Hurl send` |
| From the top up to here | `<LocalLeader>t` | `:Hurl run-to` |
| From here to the end | `<LocalLeader>e` | `:Hurl run-from` |
| The file | `<LocalLeader>r` | `:Hurl run` |
| A folder, without its [helper files](../guide/control-flow#run-another-file-hurl-run) | | `:Hurl run-folder {dir}` |
| The project | `<LocalLeader>a` | `:Hurl run-all` |
| The last run again, from any buffer | `<LocalLeader>l` | `:Hurl rerun` |
| The files that failed | | `:Hurl rerun failed` |
| The file, each time you save it or a script or `.env` file it uses | `<LocalLeader>w` | `:Hurl watch` |

`.` repeats the ones that send or run requests from the cursor. `<LocalLeader>x` stops a run.

Unsaved changes are saved first, also in scripts and `.env` files, so what you see is what is sent. A request sent on its own uses
the captures of earlier runs; use `<LocalLeader>t` when those are too old, such as an expired
token, or when it needs a capture marked `redact`, which is never saved. A folder or project run
[starts without them](../reference/defaults#values-from-earlier-runs), as in CI. A file stops at its first failure, because later requests usually depend on earlier ones.
Set [`run.continueOnError`](../reference/settings-json) to go on.

## Results

Each request line gets a mark: `✓ 200 · 12 ms`, `✗ 500 · 3 ms · 1 assert failed`, `✗ no response`,
or `⊘ skipped`. A `●` is an error status that nothing checks: add an `HTTP` line to make it pass or
fail. Failed asserts are diagnostics on their own lines, so `]d`, Trouble and your
statusline's counters work with them. Folder and project runs also fill the quickfix list, and
open it when something failed: `:cnext` walks through the failures. A check that failed in a
[script](./projects#script-hooks) is on the script's line, and one in a file that a script ran is on that file's line.

### The whole project at a glance

`<LocalLeader>T`, or `:Hurl tests`, opens a panel with every file and request of the project and
its last result. It updates after each run.

![The tests panel beside a file](../images/nvim-tests.jpg)

| Key | In the panel |
|---|---|
| `<CR>` | Opens the file at the request, in the window you came from |
| `<C-x>`, `<C-v>`, `<C-t>` | Open it in a split, a vertical split or a tab |
| `r` | Runs the request; on a file's line the file, on the top line or a project's line the project |
| `a` | Runs the project |
| `x` | Shows only failures, or everything again |
| `w` | Shows every project of the workspace, or only this one again |
| `]f`, `[f` | Next and previous failure, or error status that nothing checks |
| `P` | Every problem in the quickfix list |
| `zc`, `zo` | Folds and unfolds a file |
| `R`, `q`, `g?` | Refreshes, closes, lists the keys |

In a repository with several projects, `w` lists each one under its own heading with its tally.
`<CR>` on a heading shows only that project.

`:Hurl problems` puts every failure and error of the last results in the quickfix list, in files
that aren't open too.

Runs outside Neovim count too. After `hurl-tools run` in a terminal, the marks refresh when you
come back to the file.

## Move and edit

| Keys | Do |
|---|---|
| `]r`, `[r` | Next and previous request, with a count |
| `ir`, `ar` | Text objects: the request, and the request with its comments and the blank lines after it |
| `dar`, `yir`, `var<CR>` | Delete a request, copy one, select one and send it |
| `gO` | The file's requests in the location list, with their results |
| `<LocalLeader>g` | Any request of the project, through your picker (Telescope, fzf-lua, snacks, mini.pick) |
| `zM`, `zR`, `za` | Fold the file to a list of requests, unfold it, toggle one |
| `gcc`, `gcar` | Comment a line or a whole request out |

![A file folded to its requests](../images/nvim-folds.jpg)

## Completion, hover and fixes

The language server starts by itself; nvim-lspconfig isn't needed. Completion offers methods,
headers, sections, every query, filter and predicate, your variables, and the keys of the last
real response inside `jsonpath "$.`. After you [sync an OpenAPI description](../guide/api-sync), it
also offers the API's endpoints after a method. Bodies complete from [schemas](../guide/schemas).

On Neovim 0.11 and newer, suggestions open as you type, unless you use nvim-cmp, blink.cmp or
another completion plugin, which then shows them. `<C-x><C-o>` always works.

![Completion offering the keys of the last response inside a jsonpath](../images/nvim-complete.jpg)

The rest are Neovim's own LSP keys:

| Key | On a `.hurl` file |
|---|---|
| `K` | A variable's value and where it comes from; the docs of any keyword |
| `gd`, `<C-]>` | Where a variable is defined; `gd` on `# @before x.js` opens the script |
| `grr` | References |
| `gra` | Quick fixes: a misspelled variable, an older filter name |
| `]d`, `[d` | Next and previous problem |

`grr` and `gra` are Neovim 0.11's defaults; on 0.10, use your own mappings for
`vim.lsp.buf.references()` and `vim.lsp.buf.code_action()`. `<LocalLeader>f` formats the file
with Hurl's formatter and lays out its JSON and XML bodies, and `format_on_save = true` does it on
every `:w`.

## cURL, scratch files and snippets

- **Paste cURL.** Copy a command from a browser or from API docs and run `:Hurl paste-curl`. It
  becomes a request that uses the project's `{{host}}`. `<LocalLeader>c` copies a request as cURL.
- **Scratch file.** `:Hurl scratch` opens a file for quick tries. It has the project's variables
  and is never committed.
- **Snippets.** With LuaSnip, prefixes such as `post`, `crud` and `graphql` expand to whole
  requests. The [list](../reference/snippets) is the same as in VS Code.

## Next

[Responses, filters and history](./responses) covers the window beside your file.
