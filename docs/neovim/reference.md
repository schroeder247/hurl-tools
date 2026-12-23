# Neovim reference

Every command, key, option, highlight group and event of hurl-tools.nvim. In Neovim, the same is
in `:help hurl`.

## Commands

`:Hurl` with no argument lists them all to pick from, and `<Tab>` completes names and arguments.

### Run

| Command | Does |
|---|---|
| `:[range]Hurl send` | Sends the request under the cursor, or every request the range touches |
| `:[range]Hurl run [file]` | Runs the file, or the range |
| `:Hurl run-to` | Runs from the top up to the request under the cursor |
| `:Hurl run-from` | Runs the request under the cursor and all after it |
| `:Hurl run-folder [dir]` | Runs every file in a folder and below, each with its own project, without values saved by earlier runs |
| `:Hurl run-all` | Runs the project's files (`files.patterns`), without values saved by earlier runs |
| `:Hurl rerun [failed]` | Runs the last run again, or only the project's files that have failures |
| `:Hurl cancel` | Stops running requests |
| `:Hurl watch` | Runs the file each time it, or a script, `.env` file or helper it can use, is saved. Again: stops |

### Results

| Command | Does |
|---|---|
| `:Hurl response [view]` | Shows the response of the request under the cursor: `body`, `headers`, `request`, `asserts`, `captures`, `timings` or `log` |
| `:Hurl steps` | Shows [every step of the last run](./responses#what-was-written-what-was-put-in): what was written, what was put in, and by what |
| `:Hurl tests` | Opens the [tests panel](#in-the-tests-panel): every request of the project with its last result |
| `:Hurl problems` | Puts every failure and error of the last results in the quickfix list |
| `:Hurl log [clear]` | Shows or hides the [run log](./responses#the-run-log), or empties it |
| `:Hurl clear-results` | Removes the marks and diagnostics |
| `:Hurl history` | Opens an earlier run of the file |
| `:Hurl compare` | Diffs the response with an earlier run |
| `:Hurl trace` | Opens the last run's trace |
| `:Hurl clear-history [all]` | Deletes the file's history, or the project's. Asks first |

### Write

| Command | Does |
|---|---|
| `:Hurl find [text]` | Goes to any request of the project, or straight to the one that `text` names |
| `:Hurl new [name]` | Creates a file beside the current one, with a first request (`orders` starts at `/orders`), or opens the one that is there |
| `:Hurl scratch` | Opens the project's scratch file, which is never committed |
| `:Hurl hook [phase] [script]` | Adds an `after`, `before` or `onError` [script](../guide/scripts) to the request |
| `:[range]Hurl paste-curl [register]` | Turns a cURL command into Hurl, from the clipboard, a register or the range |
| `:Hurl copy-curl` | Copies the request as cURL. Asks first when it was never sent, or changed since |
| `:Hurl export [json\|html]` | Shows Hurl's JSON model of the file, or saves it as highlighted HTML |
| `:Hurl format` | Formats the file, with its JSON and XML bodies |

### Project

| Command | Does |
|---|---|
| `:Hurl init [dir]` | Creates a project. Asks for the base URL and a first request file |
| `:Hurl profile [name\|none]` | Picks the profile the project runs with |
| `:Hurl secret set\|remove\|list [name]` | Secrets for this session |
| `:Hurl var set [name] [value]` | Changes a variable where it is stored; a new one asks where it goes. A secret is only set for this session |
| `:Hurl var session [name] [value]` | Sets a variable for this session only |
| `:Hurl var list`, `:Hurl var remove [name]` | Shows the session's variables, removes one |
| `:Hurl variables` | Opens the [variables panel](./projects#every-variable-and-where-it-comes-from) |
| `:Hurl cookies` | Opens the [cookies panel](./projects#cookies) |
| `:Hurl settings [setting]` | Opens the [settings panel](./projects#settings), or changes one setting: `key=value`, `key!`, `key&`, `key+=item`, `key-=item`; `key?` shows it |
| `:Hurl auth status\|login\|refresh\|logout\|claims` | The project's [auth](../guide/auth) |
| `:Hurl sync [spec]` | Creates or refreshes requests from [OpenAPI](../guide/api-sync) |
| `:Hurl check [dir]` | Checks the project's configuration, to the quickfix list |

### Debug and set up

| Command | Does |
|---|---|
| `:Hurl debug` | Debugs the file with nvim-dap |
| `:Hurl debug-to` | Debugs up to the request under the cursor |
| `:Hurl install [version]` | Downloads `hurl-tools`, the newest release or the one you name |
| `:Hurl health` | `:checkhealth hurl` |
| `:Hurl restart-lsp` | Restarts the language server |

## Keys

Set in `.hurl` files only. Most are under `<LocalLeader>` (`\` unless you set `maplocalleader`),
so your `<Leader>` keys keep working. The option name goes in
[`mappings`](./customize#keys).

| Key | Does | `.` | Option | `<Plug>` mapping |
|---|---|---|---|---|
| `<CR>`, `<LocalLeader>s` | Send the request; in Visual mode, the selected ones | yes | `send` | `<Plug>(hurl-send)` |
| `<LocalLeader>r` | Run the file | yes | `run_file` | `<Plug>(hurl-run-file)` |
| `<LocalLeader>t` | Run up to here | yes | `run_to` | `<Plug>(hurl-run-to)` |
| `<LocalLeader>e` | Run from here | yes | `run_from` | `<Plug>(hurl-run-from)` |
| `<LocalLeader>a` | Run the project | | `run_all` | `<Plug>(hurl-run-all)` |
| `<LocalLeader>l` | The last run again | yes | `rerun` | `<Plug>(hurl-rerun)` |
| `<LocalLeader>x` | Stop | | `cancel` | `<Plug>(hurl-cancel)` |
| `<LocalLeader>w` | Watch, on and off | | `watch` | `<Plug>(hurl-watch)` |
| `<LocalLeader>o` | Response, show and hide | | `response` | `<Plug>(hurl-response)` |
| `<LocalLeader>p` | Pick a profile | | `profile` | `<Plug>(hurl-profile)` |
| `<LocalLeader>g` | Find a request | | `find` | `<Plug>(hurl-find)` |
| `<LocalLeader>T` | The tests panel | | `tests` | `<Plug>(hurl-tests)` |
| `<LocalLeader>v` | The variables panel | | `variables` | `<Plug>(hurl-variables)` |
| `<LocalLeader>,` | The project's settings | | `settings` | `<Plug>(hurl-settings)` |
| `<LocalLeader>L` | The run log, show and hide | | `log` | `<Plug>(hurl-log)` |
| `gd` | Go to where a variable is set, or to a hook's script | | `definition` | `<Plug>(hurl-definition)` |
| `<LocalLeader>c` | Copy as cURL | | `copy_curl` | `<Plug>(hurl-copy-curl)` |
| `<LocalLeader>d` | Debug up to here | | `debug` | `<Plug>(hurl-debug)` |
| `<LocalLeader>h` | Open an earlier run | | `history` | `<Plug>(hurl-history)` |
| `<LocalLeader>f` | Format | | `format` | `<Plug>(hurl-format)` |
| `gO` | The file's requests | | `outline` | `<Plug>(hurl-outline)` |
| `]r`, `[r` | Next and previous request | | `next_request`, `prev_request` | `<Plug>(hurl-next-request)`, `<Plug>(hurl-prev-request)` |
| `ir`, `ar` | Text objects | | `inner_request`, `around_request` | `<Plug>(hurl-inner-request)`, `<Plug>(hurl-around-request)` |

### In the response window

These are fixed.

| Key | Does |
|---|---|
| `1` to `7` | Body, Headers, Request, Asserts, Captures, Timings, Log |
| `<Tab>`, `<S-Tab>` | Next and previous view |
| `]r`, `[r` | The next and previous request's result |
| `<CR>`, `gd` | Go to the request in its file |
| `yp`, `yv` | Copy the JSONPath, or the value |
| `A`, `C` | Pick an assert for the value and add it, or capture it |
| `f`, `F` | Filter the body, clear the filter |
| `R` | Send again |
| `D` | Compare with an earlier run |
| `S`, `E` | Save the body, open it in a tab |
| `<CR>`, `o`, `d` | In the Log: open a step or what made a change, show the step's response, compare written and sent |
| `zR`, `zM` | In the Log: open and close every step |
| `q`, `g?` | Close, list the keys |

### In the tests panel

| Key | Does |
|---|---|
| `<CR>` | Opens the file at the request, in the window you came from |
| `<C-x>`, `<C-v>`, `<C-t>` | Open it in a split, a vertical split or a tab |
| `r` | Runs the request, the file, or on the top line or a project's line the project |
| `a` | Runs the project |
| `x` | Shows only failures, or everything again |
| `w` | Shows every project of the workspace, or only this one again |
| `]f`, `[f` | Next and previous failure, or error status that nothing checks |
| `P` | Puts every problem in the quickfix list |
| `R` | Refreshes |
| `q`, `g?` | Close, list the keys |

### In the variables panel

| Key | Does |
|---|---|
| `<CR>` | Goes to where the value is set. On a heading, opens the level or unfolds the group |
| `<C-x>`, `<C-v>`, `<C-t>` | Do the same in a split, a vertical split or a tab |
| `c` | Changes the value in the file that stores it |
| `a` | Adds a variable to the file, profile or session you pick |
| `D` | Deletes the value from its file, after asking |
| `s`, `x` | Set a value for this session only, remove it |
| `S` | Sets a secret for this session |
| `p` | Picks the profile |
| `e` | Opens the file the value is in, or the level's settings |
| `y` | Copies the value, unless it is a secret |
| `o` | Shows or hides the overridden values |
| `R` | Refreshes |
| `q`, `g?` | Close, list the keys |

### In the cookies panel

| Key | Does |
|---|---|
| `<CR>` | Goes to what set the cookie |
| `<C-x>`, `<C-v>`, `<C-t>` | Do the same in a split, a vertical split or a tab |
| `K` | Shows every detail and the whole value |
| `c` | Changes the value |
| `a` | Adds a cookie, to the domain under the cursor |
| `D` | Deletes the cookie. On a domain, all of its cookies, after asking |
| `X` | Deletes every cookie of the project, after asking |
| `y` | Copies the value |
| `R` | Refreshes |
| `q`, `g?` | Close, list the keys |

### In the settings panel

| Key | Does |
|---|---|
| `<CR>`, `c` | Changes the setting: flips `true` and `false`, else asks. A list opens in a buffer that `:w` saves |
| `D` | Resets it: removes it from `settings.json` |
| `s` | Picks whose settings to show and change: the project, a level above, a profile |
| `o` | Shows only what is set, or every setting |
| `K` | Shows every detail |
| `e` | Opens `settings.json` at the setting |
| `<C-x>`, `<C-v>`, `<C-t>` | Do the same in a split, a vertical split or a tab |
| `p` | Picks the profile runs use |
| `y` | Copies the setting's name |
| `]]`, `[[` | Next and previous section; `zM` folds them all |
| `R` | Refreshes |
| `q`, `g?` | Close, list the keys |

## Options

A misspelled option or a value of the wrong type is reported when the plugin loads and in
`:checkhealth hurl`.

| Option | Default | Does |
|---|---|---|
| `cmd` | `nil` | Path to `hurl-tools`. `nil` uses the newer of the one on `PATH` and the one from `:Hurl install`, else one a VS Code extension bundles |
| `lsp` | `true` | Starts the language server |
| `lsp_opts` | `{}` | Merged into the client's configuration |
| `dap` | `true` | Registers with nvim-dap when it is installed |
| `format_on_save` | `false` | Formats on `:w` |
| `treesitter` | `true` | Uses tree-sitter highlighting when a Hurl parser is installed |
| `mappings` | [above](#keys) | Keys by action, or `false` |
| `folds` | `true` | A fold per request, and per section inside it |
| `codelens` | `false` | Shows Run and Debug above requests |
| `completion` | `true` | Suggestions as you type, on 0.11 and newer |
| `results.virtual_text` | `true` | Marks at the end of request lines |
| `results.diagnostics` | `true` | Failed asserts as diagnostics |
| `results.from_cache` | `true` | Shows results of runs outside Neovim |
| `response.position` | `"auto"` | `"right"`, `"below"`, `"tab"`, `"float"`, or `"auto"`: right from 140 columns, else below |
| `response.open_on_run` | `true` | Opens the window after a run |
| `response.stay` | `true` | Keeps the cursor in the `.hurl` file |
| `response.format_limit` | `2097152` | Largest body to format, in bytes |
| `prompt_secrets` | `true` | Asks for required secrets before a run |
| `ui` | `"float"` | Choices and prompts open in small popups at the cursor. `"vim"` uses `vim.ui`, the command line |

## Highlight groups

| Group | Marks | Links to |
|---|---|---|
| `HurlPass` | Passed requests and asserts | `DiagnosticOk` |
| `HurlFail` | Failed ones, errors | `DiagnosticError` |
| `HurlSkipped` | Skipped requests | `DiagnosticHint` |
| `HurlRunning` | Running requests | `DiagnosticInfo` |
| `HurlWarn` | Not sent, filter notes | `DiagnosticWarn` |
| `HurlSection` | Headings in the response | `Title` |
| `HurlMuted` | Notes and timings | `Comment` |
| `HurlView`, `HurlViewActive` | The view names in the window bar | `TabLine`, `TabLineSel` |
| `HurlHeaderName`, `HurlHeaderUrl` | The request's `# @name` in the window bar, or its path | `Title`, `Normal` |
| `HurlDiffAdded`, `HurlDiffChanged`, `HurlDiffRemoved` | In the Log view, what a script, `auth` or a cookie put in, changed or took out | `Added`, `Changed`, `Removed` |

These color the [run log](./responses#the-run-log):

| Group | Colors | Links to |
|---|---|---|
| `HurlLogRule` | The rule before each run | `FloatBorder` |
| `HurlLogTitle` | What ran | `Title` |
| `HurlLogTime` | Durations | `Number` |
| `HurlLogLink` | Places `<CR>` opens | `Underlined` |
| `HurlLogError` | Hurl's and scripts' errors | `DiagnosticError` |
| `HurlLogNote` | Notes | `DiagnosticInfo` |
| `HurlLogScript` | A script's name before its lines | `Special` |
| `HurlLogGutter` | Line numbers in Hurl's errors | `LineNr` |

The method and the status in the bar and the log are colored blocks. Each takes its background from
the color of a standard group:

| Group | Block | Color from |
|---|---|---|
| `HurlBadgeGet` | `GET` and `HEAD` | `DiagnosticOk` |
| `HurlBadgePost` | `POST` | `DiagnosticWarn` |
| `HurlBadgePut` | `PUT` | `DiagnosticHint` |
| `HurlBadgePatch` | `PATCH` | `Constant`, or purple where that is the color of plain text |
| `HurlBadgeDelete` | `DELETE` | `DiagnosticError` |
| `HurlBadgeOther` | `OPTIONS` and other methods | `Comment` |
| `HurlBadge2xx` | A 2xx status | `DiagnosticOk` |
| `HurlBadge3xx` | A 3xx status | `DiagnosticInfo` |
| `HurlBadge4xx` | A 4xx status | `DiagnosticWarn` |
| `HurlBadge5xx` | A 5xx status | `DiagnosticError` |

## Events

`User` autocommands, with their facts in `ev.data`:

| Event | Fields |
|---|---|
| `HurlRunPre` | `file` or `files`, `root`, `profile`, `label` |
| `HurlRunPost` | `file`, `files`, `root`, `profile`, `exit_code`, `requests`, `failed`, `skipped`, `results` (per request: `line`, `status`, `asserts`, `captures`), `cancelled` |

## Lua functions

| Function | Does |
|---|---|
| `require("hurl").setup(opts)` | Sets options |
| `require("hurl").statusline()` | Text for a statusline |
| `require("hurl").select_profile(name)` | Uses a profile, `"none"` for none, or asks |
| `require("hurl.run").send()`, `run_to()`, `run_from()`, `run_file(file)`, `run_folder(dir)`, `run_project(root)`, `rerun()`, `cancel()` | What the commands do |
| `require("hurl.run").run_range(first, last)` | Runs the requests those lines touch |
| `require("hurl.run").execute(request, on_done)` | Runs requests [from your own code](./customize#run-requests-from-your-own-lua) |
| `require("hurl.response").toggle()`, `close()`, `set_view(view)` | The response window |
| `require("hurl.project").root(file)`, `current_root()`, `profiles(root)` | The project's folder and profile names |

## Help files

| `:help` | Holds |
|---|---|
| `hurl-tutorial` | The manual, step by step, from a first request to CI |
| `hurl` | The plugin: commands, keys, options, Lua, recipes, troubleshooting |
| `hurl-project` | Projects, variables, secrets, auth, cookies, scripts, sync, CI |
| `hurl-language` | Every section, query, filter, predicate and option, such as `:help hurl-filter-regex` |
| `hurl-settings` | Every key of `.hurl/settings.json` |
