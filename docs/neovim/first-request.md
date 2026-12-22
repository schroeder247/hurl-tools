# Your first request in Neovim

This page takes you from nothing to a passing test in about ten minutes. It uses GitLab's
public API, which needs no account.

::: tip Prefer to learn inside Neovim?
Open any `.hurl` file and run `:Tutor hurl` for the same steps, hands-on. `:help hurl-tutorial`
is the long version, from here to script hooks and CI.
:::

## Install

You need Neovim 0.10 or newer. Add the plugin with your plugin manager:

::: code-group

```lua [lazy.nvim]
{ "schroeder247/hurl-tools.nvim", ft = "hurl", opts = {} }
```

```lua [vim.pack (0.12)]
vim.pack.add({ "https://github.com/schroeder247/hurl-tools.nvim" })
```

```bash [by hand]
git clone https://github.com/schroeder247/hurl-tools.nvim \
  ~/.local/share/nvim/site/pack/hurl/start/hurl-tools.nvim
nvim -c "helptags ALL" -c q
```

:::

Then open a file whose name ends in `.hurl`, and get `hurl-tools`, the program that sends the
requests (Hurl itself is inside it):

```vim
:Hurl install
:checkhealth hurl
```

`:Hurl install` works on Linux and macOS. On Windows, download `hurl-tools` from the
[releases](https://github.com/schroeder247/hurl-tools/releases) and put it on your `PATH`. You
are ready when the health check says OK for `hurl-tools`.

The same `hurl-tools` is then on the `PATH` of `:terminal` too.

::: details Loading the plugin before a .hurl file is open
With `ft = "hurl"`, lazy.nvim loads the plugin with the first `.hurl` file, so `:Hurl` doesn't
exist before that. Add `cmd = "Hurl"` to have it everywhere, for example for `:Hurl init`.
:::

## Create a project

A project is a folder with a `.hurl/` folder in it, for settings, variables and scripts:

```vim
:Hurl init ~/code/gitlab-tests
```

It asks for the API's base URL. Give it:

```text
https://gitlab.com/api/v4
```

The URL is saved as `host` in `.hurl/.env`, and `.hurl/settings.json` opens. There is nothing to
change in it yet, so move into the folder and make a request file:

```vim
:cd ~/code/gitlab-tests
:Hurl new project
```

## Send it

Change the request in `project.hurl` to:

```hurl
GET {{host}}/projects/gitlab-org%2Fgitlab
HTTP 200
```

That is a complete Hurl file: a method and a URL, and the status you expect. Put the cursor on
it and press `<CR>`.

A mark such as `✓ 200 · 312 ms` appears on the request line and the response opens beside the
file, while your cursor stays where it was. Press `.` to send it again, like any other change
you repeat.

![A run in Neovim: marks on each request, a failed assert as a diagnostic, the response window](../images/nvim-run.jpg)

## Turn it into a test

Go to the response window (`<C-w>w`), put the cursor on `"GitLab"` in the `"name"`
line and press `A`. It lists the asserts that fit. Pick the one with `==`, and the request checks
that value from now on:

```hurl
GET {{host}}/projects/gitlab-org%2Fgitlab
HTTP 200
[Asserts]
jsonpath "$.name" == "GitLab"
```

Change `GitLab` to something wrong and send it again. The mark turns to `✗`, and the assert's
line gets a diagnostic with the actual and the expected value. `]d` jumps to it, as with any
diagnostic.

## Use a value in the next request

Put the cursor on `"id"` in the response, press `C`, and name it `project_id`. Then add a
second request that uses it:

```hurl
GET {{host}}/projects/gitlab-org%2Fgitlab
HTTP 200
[Captures]
project_id: jsonpath "$.id"
[Asserts]
jsonpath "$.name" == "GitLab"

GET {{host}}/projects/{{project_id}}/repository/tags
HTTP 200
[Asserts]
jsonpath "$" count > 0
```

With the cursor on the second request, press `<LocalLeader>t` to run everything from the top to
here, so the capture gets its value first. From then on, `<CR>` on the second request alone uses
the value of the last run.

`<LocalLeader>` is `\` unless you set `maplocalleader`.

## The keys to remember

| Key | Does |
|---|---|
| `<CR>`, then `.` | Send the request, and send it again |
| `<LocalLeader>t` | Run from the top up to here |
| `<LocalLeader>r` | Run the file |
| `<LocalLeader>o` | Show or hide the response |
| `1` to `6`, or `<Tab>` | In the response: Body, Headers, Request, Asserts, Captures, Timings |
| `A`, `C` | In the response: assert the value, capture it |
| `g?` | In the response: every key |

## Next

- [Running, moving and editing](./running): bigger runs, text objects, folds, completion.
- [Hurl from basic to advanced](../guide/hurl-language): what you can write in a `.hurl` file.
- [Projects, profiles and secrets](./projects): one set of requests for dev, staging and prod.
