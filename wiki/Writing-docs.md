The project's documentation lives in five places. Each has one job, and they link to each
other instead of repeating each other.

| Where | Job | Reader | Keep it |
|---|---|---|---|
| [README](https://github.com/schroeder247/hurl-tools#readme) | The pitch: what it is, why, how to install, a 60-second start | Someone deciding whether to try it | Short. One screen of value, then links |
| [Extension README](https://github.com/schroeder247/hurl-tools/blob/main/editors/vscode/README.md) | The Marketplace page | Someone browsing extensions | Features with pictures, then links |
| [User guide](https://schroeder247.github.io/hurl-tools/) (`docs/`) | The complete, searchable guide and reference: every feature, command and setting | A user looking something up | Complete and exact. Organized by feature |
| Neovim help (`editors/nvim/doc/`, `editors/nvim/tutor/`) | The manual, reference and `:Tutor` inside Neovim | Someone in Neovim, maybe offline | Complete. The guide's Neovim pages say the same with pictures |
| This wiki (`wiki/`) | Learning: paths, tutorials, recipes, FAQ, and contributor docs | A user learning, or a contributor | Task-shaped. Link to the guide for details |

**Where does a new page go?**

- It explains a feature or lists options → the guide.
- It walks someone through a task from start to finish → a wiki tutorial.
- It's a short answer to "how do I..." → a wiki recipe, or the FAQ.
- It's about working on the code → the wiki's Contribute section.
- It's in the README → only if a new user needs it before installing.

When a feature changes, update the guide; the wiki and READMEs link to it and don't need
to change unless a tutorial's steps do.

## Style

- Lead with what the reader can do, not with how it works.
- Short sentences, plain words, full sentences in lists.
- Name UI the way the UI does: **Hurl: Set Secret**, the **Testing** view.
- Every example should run. Tutorials and recipes in particular are tested against live
  APIs before they're published; say which API, and prefer ones that need no sign-up.
- Link to the guide rather than repeating a table or a list of options.

## The user guide (`docs/`)

A [VitePress](https://vitepress.dev) site, published to GitHub Pages by
[`docs.yml`](https://github.com/schroeder247/hurl-tools/blob/main/.github/workflows/docs.yml)
on every merge to `main`.

```bash
cd docs
npm ci
npm run dev          # live preview at http://localhost:5173/hurl-tools/
npm run build        # what CI runs: fails on dead links
```

- Pages: `docs/guide/*.md`, `docs/neovim/*.md` and `docs/reference/*.md`. Add new pages to the sidebar in
  `docs/.vitepress/config.mts`.
- ` ```hurl ` code blocks are highlighted with the extension's own grammar.
- `{{variables}}` are safe in prose and code: the config escapes them for Vue.
- A raw `<name>` outside backticks breaks the build; write `` `HURL_SECRET_<name>` ``.

### Generated pages, and the check that nothing is missing

The Hurl language reference, the snippets page and the settings help come from the same sources
the editors use. Never edit them by hand:

```bash
python3 scripts/gen-docs.py           # write docs/reference/hurl-language.md, snippets.md,
                                      # and Neovim's hurl-language.txt, hurl-settings.txt
python3 scripts/gen-docs.py --check   # what CI runs
```

The check also fails when a VS Code command or setting, a settings.json key, or a Neovim command,
key, option or highlight group isn't in its reference page. So when you add one, document it in
`docs/reference/extension.md`, `docs/reference/settings-json.md`, or both `docs/neovim/reference.md`
and `editors/nvim/doc/hurl.txt`.

## Neovim help (`editors/nvim/doc/`)

Lines are at most 78 columns, and every topic has a `*tag*`. The plugin's tests fail on a duplicate
tag or a `|link|` to a tag that doesn't exist. Read a page with
`nvim -c "helptags editors/nvim/doc" -c "set rtp^=editors/nvim" -c "help hurl"`.

## This wiki (`wiki/`)

The wiki is generated from the repository's `wiki/` folder: every merge to `main` that
touches it publishes it (`.github/workflows/wiki.yml`). Edits made on github.com are
overwritten, so change the files and open a pull request.

- One file per page. The file name is the page name, with `-` for spaces:
  `Run-your-tests-in-CI.md` is the page "Run your tests in CI".
- Link between pages by name, without `.md`: `[Recipes](Recipes#upload-a-file)`.
- `_Sidebar.md` is the navigation on every page; add new pages there. `_Footer.md` is the
  footer.
- Link to the guide with full URLs (`https://schroeder247.github.io/hurl-tools/...`).
- The workflow checks that every wiki link points at a page that exists.

## Screenshots

Screenshots in the guide (`docs/images/`) come from the integration tests, so they show the
real extension ([Testing](Testing)). After a run with `HURL_ITEST_SHOTS`:

1. Crop the 1680x1050 shot to the VS Code window: the region from (120, 75) to (1560, 975).
2. Paint over the test host's notification toasts, unless the toast is the point of the
   picture.
3. Save as JPEG in `docs/images/`, and give it alt text that says what it shows.
