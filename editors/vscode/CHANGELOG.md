# Changelog

All notable changes to the Hurl extension for VS Code. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/): a minor version adds features, a patch
version only fixes bugs, and settings, commands and the `.hurl/` layout keep working
across minor versions. Before 1.0, a patch version can also add features and change behavior;
its notes say what to check. Release tags are `v<version>`; every 0.x version is a pre-release.

## [Unreleased]

### Changed
- **A run of a folder or a whole project starts without saved captures and cookies**, in VS Code, Neovim and a terminal, so it gives the same result every time and in CI. A request or file you run by itself, and **Rerun Failed Tests**, still start with them. A run that lacks a saved value says so. `"run": { "savedValues": true }`, `--saved-values` and `--fresh` choose otherwise.
- **Scripts may take 30 seconds** instead of 5 (`scripts.timeoutMs`), enough to log in or poll a slow API.
- **A response written to a file or another program** stays as the server sent it: `hurl-tools run users.hurl > users.json` no longer reformats or colors it.
- **`run.jobs` is the number of CPU cores unless set**, as in Hurl, and `1` now runs one file at a time.

### Added
- **[Defaults, and why](https://schroeder247.github.io/hurl-tools/reference/defaults)**: what happens when you set nothing, and the reason. The settings page says it at each setting.

### Fixed
- **A cookie from one file reaches the next in the same run** also when no file has scripts or captures. It used to arrive only in the run after.
- **Test Explorer runs the files of a folder in the order of their names**, as a terminal does.
- **`"progressBar": false`** turns the progress bar off.
- **Folders you copy, check out, rename or delete** show up right away in Test Explorer and the Hurl view. On Linux, their files were usually missed until the next refresh.
- **Go to a setting in `settings.json`** from the settings page right after changing it lands on that setting. It could open the file at its first line.

## [0.2.2] - 2026-12-23

**Update if you use 0.2.1 with folders you don't trust.** In Restricted Mode, 0.2.1 still ran API sync, so an untrusted project could have your secrets sent to a server it chose. This release stops that. Still a pre-release, and not on the Marketplace or Open VSX: install the `.vsix` from this release. The highlights:

- **See what a run did**: every step in a Log tab, with what scripts, `auth` and cookies put into each request.
- **A settings page** in VS Code, and `:Hurl settings` in Neovim.
- **Files pass captured values on** to the files after them in the same run.
- **The same variable has the same value** in a run, the debugger and the editor.

Three changes can affect a project that works today:

- **Redirects** are followed only with `"location": true` in the `http` section of `.hurl/settings.json`.
- **Each profile has its own captured values and cookies**: log in once more per profile.
- **`hurl-tools run` in a terminal or CI keeps captured values** in `.hurl/.env.cache` for later runs.

[hurl-tools.nvim](https://github.com/schroeder247/hurl-tools.nvim) is released with it; update the plugin and `hurl-tools` together.

### Added
- **The Log tab shows every step of a run, and what was put into each request.** It sits beside the response's Body: requests that scripts ran with `hurl.run()`, tries sent again and skipped requests are all there, each with its own response. Whatever a script, `auth` or a cookie added, changed or removed is marked as a diff and links to the script line or request that did it. **Hurl: Show Run Log** opens it, also for runs in Run history. In Neovim it is the response window's seventh view, `:Hurl steps`.
- **A Cookies view** in the sidebar lists the cookies kept between runs with what set each one, to edit, add and delete them. In Neovim, `:Hurl cookies`; in the debugger, the **Cookie Jar** scope; in a terminal, `hurl-tools cookies`.
- **A settings page for `.hurl/settings.json`.** **Hurl: Open Project Settings** lists every setting with its default, the value runs use and where it comes from, with a tab for the project, each workspace level and each profile. A change edits only that value, keeps comments, and can be undone. In a terminal, `hurl-tools settings`.
- **Settings in Neovim.** `:Hurl settings` opens the same list as a panel, and `:Hurl settings http.maxTime=30` changes one as `:set` does, with completion. `.hurl/settings.json` itself gets completion, hover and checks, and misspelled plugin options are reported instead of ignored.
- **Create Hurl Project fits Hurl files you already have.** It asks for no URL and changes none of them: it reads your Makefile, scripts, CI and README, loads the variables file they pass to Hurl, takes over `--variable` values, and lists the names that still need one. The same in Neovim (`:Hurl init`) and with `hurl-tools init`.
- **Send without saving a file.** **Hurl: New Scratch Request** (also in **File > New File...**) opens a request to try things in, kept out of Git and test runs. Sending from an unsaved tab works too.
- **Pasting a cURL command** on an empty line of a `.hurl` file pastes the Hurl request.
- **Scripts have `URL`, `URLSearchParams`, `setTimeout`, `setInterval` and `structuredClone`**, so signing a path or waiting needs no workaround.
- **`retry({ wait: 2000 })`** in an `@onError` script sends the request again after a wait, for example the one in `Retry-After`. The wait doesn't count toward `scripts.timeoutMs`.
- **Scripts are quicker to work on in Neovim.** `:Hurl send` in a script tries it on the last request, watch mode also reacts to scripts, `.env` files and helpers, failed checks are marked on the script's line, and `console.log()` shows in the response's Log view. `:Hurl rerun failed` runs only the files with failures, and `:Hurl find login` goes straight to a request.
- **VS Code's own Hurl settings are in groups**: editor, runs and responses, testing, project checks, AI agents, and tools.
- **Files pass values on.** What a file captures, or its scripts set, the files after it in the same run can use as `{{name}}`. A login file followed by the files that need its token now works in one `hurl-tools run` and in CI, as it did in Test Explorer. A capture marked `redact` is passed on too, and never saved.
- **`steps.from("login.hurl").login`** gives a script the requests of another file, with their responses and captures: from this run, or from the last one.

### Changed
- **`hurl-tools run` keeps captured values for later runs**, as the editors do. It used to need `--cache-captures`, which now adds what scripts set with `vars.set()`.
- **A run that lacks a value names the file that captures it.**
- **Numbers and lists keep their type in scripts** when they come from an earlier run.
- **Ctrl+Enter above the first request sends that request**, as in a new project's `example.hurl`.
- **A request without a response section** is a hint, not a warning.
- **Comparing two responses or runs puts the older one on the left.**
- **Each profile keeps its own captured values and cookies**, so a token or session from `dev` is never sent to `staging` or `prod`. Log in once after switching; a run that lacks a value says which profile has it. Scripts see earlier `steps` of the current profile only. The Cookies view, `:Hurl cookies` and `hurl-tools cookies --profile` show one profile's cookies. The files are `.hurl/.env.cache.<profile>` and `.hurl/cache/cookies.<profile>.txt`.
- **Redirects are followed only when you turn them on**, as in plain Hurl: with `"location": true` in the `http` section of `.hurl/settings.json`, or `location: true` in a request's `[Options]`. Adding anything to that section, even a timeout, used to turn them on.
- **Long runs with scripts are much faster.** Each request used to take longer than the one before: 800 requests with a script took 36 seconds and now take about 9. Runs of many files also spend less time on history.
- **A variable with no value is reported once per file**, not at every use. In a folder without a Hurl project it is only a note, because its value may come from the command line.
- **A profile can turn certificate checks back on** with `"insecure": false`, when the project skips them. It could only turn them off.

### Fixed
- **Agents and `hurl-tools sync` see the values that runs use**: from every level, `variables.files` and `HURL_ENV`. A sync no longer adds a `host` that the workspace already sets. `hurl_run` with `dryRun` and `hurl_graph` know captured values too; which hosts an agent may reach never depends on them.
- **The pipeline, notebooks and Neovim find requests with any method**, by the same rules as the editor.
- **A run, the debugger and the editor use the same value for a variable.** With `variables.files` in `settings.json`, or captured values from an earlier run, each could pick another one. The nearest level now always wins: a project's `.env` over a file the workspace's settings name, too. In a level, the files that settings name win over captured values, whether or not there is a `.env`.
- **Typing `{{name}}` quickly no longer leaves a stray `}`** after it when VS Code is busy.
- **Requests with any method show in the outline, folding, CodeLens and completion**, such as `LOCK` or `PURGE`. Lines that look like a request inside a ``` body no longer do.
- **`hurl-tools profiles` lists the workspace's profiles too**, in alphabetical order.
- **`hurl-tools run` over several projects** works with a folder called `run`, and with options written together (`-oout.json`), which left a copy of the file in each project.
- **A folder you don't trust can't sync API descriptions.** In Restricted Mode, **Sync API Schemas** and **Pull from OpenAPI/Swagger** still ran, and such a project could have its download send your secrets to a server it chose. The editor also no longer asks for a project's secrets before you trust it, and the settings page offers to manage trust.
- **Stepping through a script from its first line** goes line by line. It ran the whole script and stopped in internal code.
- **`cookies.set()` refuses what a cookie can't hold**, such as a `;` in a value or an invalid expiry, instead of saving a broken cookie. Its `expires` also takes a `Date` without a type error.
- **A script that waits on a timer stops at its time limit.** It ran until the timer fired, or for good with `setInterval`.
- **The integrated terminal finds the extension's `hurl-tools`** when your shell's startup files put an older one first.
- **Show Request Pipeline in a notebook** shows the whole file, not one cell.
- **Setting names on the settings page** can be read in the light high contrast theme, and very long values in the Log tab scroll.
- **`hurl-tools check` no longer warns about `.env.cache.<profile>` files**, and a run stopped by a wrong setting says how to find it.
- **One broken request no longer stops the others.** Send, Run to here and `hurl-tools run --at-line`, `--to-line` and `--from-line` leave out requests with a syntax error outside the ones they run. They used to send nothing.
- **Sending a request below one with a method of your own**, such as `SEARCH`, sends the right one. It sent the request before it.
- **Enter after a URL no longer rewrites it.** `GET {{host}}/health` could turn into a snippet, `/token` into `/{{token}}`, and a synced API could swap the host variable you typed. Snippets are offered at the start of a line only.
- **A half-typed variable completes.** `{{to` and <kbd>Tab</kbd> inserted a whole request inside the braces.
- **A request polled with `retry` shows its last result.** A poll that passed read as "7 requests, 2 failed", and Send opened the first failed try.
- **A script that fails keeps what it logged**, and a failed `hurl.run()` names the cause, such as an undefined variable. The problem also shows on that line in the file that was run.
- **Valid scripts are no longer underlined** when they put numbers or objects in variables or compute with them.
- **The message beside a failed line** says what was wrong first: "Assert status code: actual value is <429>".
- **Secrets set as `HURL_SECRET_<name>`** in the environment are not asked for again.
- **Neovim: runs work again in projects with required secrets and a subfolder in `.hurl/scripts/`.** Every run stopped with a Lua error. A secret used only by a file that a script runs is now asked for too.
- **Neovim: a request that Hurl retried counts once.** Polling with `retry:` that succeeded was reported as several failed requests.
- **Neovim: Copy as cURL no longer copies the old command** of a request you edited, or that ran with another profile.
- **What a hook changes is sent when `run.parallel` is on.** Hurl read the original file, so a header set by a `@before` script was left out.
- **Retries wait one second by default**, as Hurl does. Without a `run` section in settings they were sent with no wait.
- **Paste cURL as Hurl keeps `location: true`** unless your settings follow redirects.
- **Scripts can sign GraphQL requests.** In a `@before` script, `request.body` is now the JSON that is sent, not the text in the file, and quotes in variables are escaped as Hurl does. A signature over the body didn't match.
- **`hurl-tools run` without files runs every file of the project** when settings name no `files.patterns`. It stopped with an error.
- **Files with the same name in different folders keep their own results.** `users/list.hurl` and `posts/list.hurl` in one run could both show the results of the first.
- **A run of many files no longer pushes older runs out of the history.** Every file's record held the events of the whole run, so one run of 80 files filled it.
- **Results of a file with hooks are no longer lost** when a file without hooks runs after it in the same run. They were missing from `--json`, reports and the editors.
- **Secrets are masked when they are encoded**, as in a URL, a form or a JSON string. A password with characters such as `&` or `"` could show in the copied cURL command and in recorded runs.
- **A cookie that isn't valid UTF-8** no longer hides every other kept cookie, and runs that end at the same moment no longer read a half-written cookie file.
- **The run trace lists the failed asserts** of a request that `@onError` sent again. The list was empty.
- **Problems in a `settings.json` with comments** are shown on the right line, and a missing `scripts.onError` file is reported like the other hooks.
- **`js cookies.delete()` in the Debug Console** changes the cookies the next request sends. It did nothing.
- **Completion and checks find schemas pulled right after VS Code starts**, or together with a new folder. They could be missed until a schema file changed again.
- **Neovim shows long numbers exactly** in stored responses and captured values: an id such as `1871234567890123456` lost its last digits.
- **Neovim finds a `hurl-tools` that is too old** and says so, instead of failing in unclear ways.
- **Neovim's settings and variables panels** open below the response when the window is narrow, a request that got no answer says "no response" instead of "not sent", stored results name the profile they ran with, and **`:Hurl compare`** lists each run's profile.

## [0.2.1] - 2026-12-21

Fixes from testing 0.2.0 hard in both editors. Worth updating for: 0.2.0 could lose unsaved
edits to variables, and sent `zip=007` from a `.env` file as `7`. Still a pre-release, and not
on the Marketplace or Open VSX: install the `.vsix` from this release.

[hurl-tools.nvim](https://github.com/schroeder247/hurl-tools.nvim) gets fixes too: no error on
Neovim 0.11 when a `.hurl` file opens, results that stay on their own request when the file
changes during a run, and runs that stop when you quit.

### Changed
- **A file run with `hurl.run()` that fails now fails the request that ran it**, and so the run and its reports. A loop that didn't check each result passed with exit code 0. Pass `allowFailure: true` when a failure is expected, such as while polling.
- **`hurl-tools run <folder>` leaves helper files out** (`_name.hurl`, `# @library`, files a hook calls with `vars`), like a run of the whole project, prints a line per file, and fails when the folder has no `.hurl` files.
- **A script that runs out of time says which setting to raise** (`scripts.timeoutMs`, 5 seconds by default). A loop over many test cases can need more.
- **Paste cURL as Hurl has its own converter** and reads commands from bash, PowerShell and cmd.exe: forms, uploads, `-G`, `--json`, `--data-urlencode`, cookies, client certificates and retries. `$TOKEN` becomes `{{TOKEN}}`, and an option Hurl has no equivalent for is named in a comment instead of being dropped or failing the paste.
- **The Debug Console** takes `name == value` and `name != value`, `{{newUuid}}` and other functions, and refuses names Hurl reserves.
- **The pipeline graph** waits for a pause in typing before it draws, keeps its scroll position, shows skipped requests as neither passed nor failed, and links variables set in `[Options]` to the requests that use them.

### Fixed
- **`hurl-tools run <folder>` runs hooks.** It skipped every script without saying so.
- **Captured values can't be committed by accident.** A run adds `.hurl/.env.cache` (and `.env.local`, when a script saves to it) to `.hurl/.gitignore` when no rule covers it yet. Only projects made with **Create Hurl Project** were covered.
- **Edits to `settings.json` keep what is there.** A file that another program just wrote is read again first, one with a syntax error or unsaved changes is left alone, renames can't replace another variable or profile, and API sync keeps comments. Edits could be lost, or reported as done when they weren't.
- **Results stay on their own request while you edit.** Inserting or removing lines no longer moves a mark or response to the wrong request, and an edited request says that its result is old.
- **Run Again and Compare find the request a result came from** after the file was edited. Run Again could send whatever now stood on the old line; it says so when the request is gone.
- **Configure Auth stores nothing until it is finished**, and gives a new credential its own name when another profile or request reads the old one. It used to replace that one's value in the keychain.
- **Large and exact numbers show as sent** (`12345678901234567890`, `1.10`, `1e400`) in the response viewer, asserts, captures, diffs, notebooks and the log. They were rounded.
- **`.env` text that looks like a number stays text** when it would change as a number (`007`, `1.10`, `+49170`).
- **Adding an assert or capture** works on requests with comments on their `HTTP`, section or request lines and with multiline bodies, and escapes quotes, backslashes and `{{`.
- **Notebooks** run every request in a cell and save Markdown cells as comments. Text in a Markdown cell could break the file.
- **Commands that edit `settings.json` or `.env` no longer hang** when the file's editor was just closed and the file changed on disk. The save could wait forever, and the window then refused to close.
- **Requests skipped by their `[Options]`** (`skip: true`) show as skipped in the Testing view. They read as failed in a run that passed.
- **Stop in the Testing view stops Run Folder** between requests, and **Debug** on one request pauses at it instead of running the ones after.
- **OpenAPI pull and sync** handle circular schemas (they crashed), two operations with the same name, and names with quotes, spaces or slashes. A schema's id can't place a file outside its folder.
- **Add CI Workflow** quotes project and folder names that YAML or the shell would misread, and adds a GitLab job once.
- **An agent's run that the host check stopped** is reported as not ok. With no asserts, it read as passed.

## [0.2.0] - 2026-12-21

The second pre-release, still not on the Marketplace or Open VSX: install the `.vsix` from this
release. The highlights:

- **A debugger that steps inside a request**, takes Hurl in the Debug Console and works over Remote SSH, WSL and containers.
- **A visual editor for variables**, profiles and secrets.
- **Neovim**: [hurl-tools.nvim](https://github.com/schroeder247/hurl-tools.nvim), a full plugin on the same `hurl-tools` binary and the same `.hurl/` projects (Neovim 0.10 or later).
- **[Guides](https://schroeder247.github.io/hurl-tools/) from basic to advanced** for both editors.

### Added
- **Variable editor.** **Hurl: Edit Variables** (the pencil on the Variables & Profiles view) lists every variable the project sees, grouped by where its value comes from, with the values it overrides and those of other profiles. Edit a value in place and it saves where it is stored: a `.env` line, `settings.json` at any level, a profile, or the keychain. Environment variables and captured values are read-only. Undo takes back changes to files, newest first.
- **`hurl.log.bodyLines`** (default 20): the Hurl output channel logs the first lines of each response body, with a note of how many more; `0` logs whole bodies.
- **Step Into goes inside a request** (<kbd>F11</kbd>) and follows its data: each hook, the final request before it is sent, the response, then every capture and assert, filter by filter, with the value after each. The Variables pane shows the request (double-click to change what is sent), the time spent on DNS, connecting, TLS and waiting for each call and redirect, and where each variable's value came from.
- **The Debug Console takes Hurl.** Send a request, try a query, filter or assert on the last response, set a variable or run JavaScript, with the variables and cookies of the paused run. `save` adds what worked to the file.
- **Conditional breakpoints on requests**: an assert (`status >= 400`, `$.items count == 0`) or a variable (`user_id == 7`). Conditions were ignored.

### Changed
- **A breakpoint on the `HTTP` line, a capture or an assert pauses there**, once the response is in. It used to pause before the request.
- **`hurl-tools run` with several files prints a line per file and the totals** (`✓ users.hurl: passed (3 requests, 120 ms)`, then `2 files, 5 requests: 1 passed, 1 failed`), like `hurl --test`, instead of only the last response body, so a CI log reads as a test report. One file still prints its last response.
- **`hurl-tools check` also parses every `.hurl` file** of a project and fails on a syntax error (code `hurl-syntax`), so CI catches one without running anything. In VS Code the language server already shows these, so Problems doesn't list them twice.
- **The outcome of Run File stays in the status bar until the next run**, red with the failure count (click for Problems) or the reason a file didn't run (click for the log). It used to be a notification, which VS Code can't take back, so a failure stayed on screen beside the next run's success.
- **Paste cURL as Hurl fits the request to your project**: a URL that starts with a base URL variable's value uses the variable (`GET {{host}}/users`), `location: true` is left out when settings already follow redirects, and each request gets a response line (`HTTP 200` for reads, `HTTP *` for writes).
- **The profile picker says what each profile changes** (`host → http://localhost:3000, insecure`), has **Add Profile...**, and stays in the status bar while the response viewer has focus.
- **Compare Runs... says how each run went** (`3 requests, all passed`, `1 of 3 failed`), and lists the current run once.
- **`includes` is shown as the older name of `contains`**, like Hurl 8's run-time warning: struck through with a quick fix, at the bottom of completion, and marked `replacedBy` in `hurl_reference`.
- **Agents' default host allowlist leaves out placeholder hosts** such as `staging.example.com` from a new project's `staging` profile. Reserved names (`example.com`, `.test`, `.invalid`, `.example`) name no real API. Name one in `mcp.hosts` to allow it.

### Fixed
- **Hover docs of `htmlEscape`, `htmlUnescape`, `toInt` and `toFloat`** say what they really take: the first two lost their `<` and `>`, the others also accept a number.
- **Debugging stops at a failed assert**, on the request, with the actual and expected values, and doesn't send the requests after it, like a run. It used to note the failure in the Debug Console and go on.
- **Restart, Stop and Pause work while a request runs or a script is paused.** Restart did nothing while VS Code's JavaScript debugger was stopped in a hook.
- **Debugging uses the project's settings as a run does**: HTTP options (`insecure`, `location`, headers, proxy, certificates), `retry`, secrets, saved cookies and a profile's `insecure`. Only variables, scripts and sign-in were read. The launch options `envFile` and `insecure`, which did nothing, work too.
- **The debugger shows the project's variables** (secrets as dots) beside the captures, and Watch, hovers and the Debug Console take `host`, `{{host}}`, `{{host}}/users/{{id}}` and `status`. Objects and lists there expand.
- **What runs save (`.hurl/cache/`, `.hurl/history/`) stays out of git in every project.** Only projects made with New Project ignored it, and cookies and responses can hold tokens.
- **Editing a variable no longer changes more than its value.** Values with quotes or backslashes were saved in `.env` with escapes that runs don't read; `export` and CRLF line ends were dropped; with a name set twice, the line that has no effect was edited; and `007` or `1.10` became 7 and 1.1, also when a run read them from `settings.json`.
- **Debugging over Remote SSH, WSL, Dev Containers and Codespaces.** Pausing on a request opened the `.hurl` file's path on your own computer ("The editor could not be opened") instead of the remote one. The debug adapter's replies now carry their `command`, which VS Code needs to map paths to the remote machine.
- **Browser sign-in over Remote SSH and WSL.** The authorization-code redirect goes to `127.0.0.1` on the machine that runs hurl-tools; the extension now forwards that port to your computer before opening the browser, and warns when it can't.
- **Fresh clones ask for the secrets auth needs.** A secret read by `auth` (`{ "secret": "name" }`) counts as required, so opening a clone asks for it instead of the first run failing, and **Add CI Workflow** passes it to the job. A run that fails on a missing secret says so in the status bar, and a click sets it.
- **The language server no longer crashes on a half-typed `.env` value.** A value that was a lone quote (`TOKEN="` while typing) stopped the server at start, taking completion, hovers and checks with it.
- **Hovers show the values of the profile you picked.** With no profile picked, a variable showed a profile's value as the one in use; now unselected profiles are listed as "(not selected)" and never win, and picking one in the status bar updates hovers and checks.
- **Editing `.env` or `settings.json` updates hovers and "used but not defined" warnings** at once, also when a script, a `git pull` or another editor changes them. They used to wait until a `.hurl` file was reopened.
- **`export NAME=value` lines in `.env` files** are read as `NAME` everywhere: the language server, the Variables view, scripts and the debugger (runs already did).
- **The debugger runs a file the way Run File does.** It passed `.env` files to Hurl as they are, so `export` lines and single-quoted values failed only when debugging. Hurl's own errors (an undefined variable, a connection error) now appear in the Debug Console, which used to say only "see the Hurl output above".
- **`hurl-tools run --at-line 0`** is refused with a message instead of crashing.
- **Quieter Restricted Mode.** Opening a `.hurl` file in an untrusted folder (a fresh clone) no longer warns that requests can't run, or shows "unknown: error" in the status bar; the auth status appears once the folder is trusted.
- **Requests a run didn't reach lose their old marks.** When a run of a whole file (or up to a request) stops at a failure, the requests after it showed their ✓ from an earlier run. They now show no mark in the gutter, no stale problem, and "Not run" (skipped) in Test Explorer; the result cache drops them too.
- **A run in a terminal shows in the editor.** `hurl-tools run` (or **Run File in Terminal**, or an agent's run) updates the gutter, the response viewer and Test Explorer from the results it caches, so a passing terminal run no longer sits beside the editor's older failure.
- **`HTTP 200` counts as one assert.** Hurl checks a status line's version and status; with no version written, the Asserts tab, the log and notebooks counted that always-passing version check as a second passed assert.
- **Add CI Workflow** names a project called `api-tests` `api-tests.yml`, not `api-tests-api-tests.yml` (same for the GitLab job).
- **Warnings print once.** `hurl-tools` printed a warning such as unset required secrets twice: as a timestamped `WARN` log line and as `warning:`. It is logged too only when logs go to a file (`HURL_TOOLS_LOG_FILE`).
- **Agents' guessed arguments work**: `hurl_send` with a `file` runs it as `hurl_run` does, and `hurl_reference` takes `topic` (a kind or a keyword) or `keyword`, instead of failing with "failed to deserialize parameters".
- A file with JavaScript hooks in a run of several files failed with "the argument '--no-output' cannot be used multiple times".

## [0.1.0] - 2026-12-18

The first pre-release: the VS Code extension for every platform (Linux x64/arm64, Alpine,
macOS Intel/Apple silicon, Windows x64) with Hurl 8.1, the language server, debugger,
runner and MCP server bundled, plus the `hurl-tools` CLI for terminals and CI
(`scripts/install.sh`). Needs VS Code 1.91 or later. Not on the Marketplace or Open VSX yet:
install the `.vsix` from this release. The notes below are the changes since the preview
builds.

### Added
- **Hashing and HMAC in scripts.** `hurl.hmac("sha256", secret, payload, "base64")` and `hurl.hash("sha256", body)` sign and hash in one line, and the standard Web Crypto calls work too (`crypto.subtle.digest`, `importKey`/`sign`/`verify` with HMAC, `crypto.getRandomValues`, `crypto.randomUUID`), with `TextEncoder`, `TextDecoder`, `btoa` and `atob`. SHA-1, SHA-256, SHA-384 and SHA-512, computed natively. HMAC request signing needed a hand-written SHA-256 before.
- **`hurl-tools` in the integrated terminal.** The extension puts the `hurl-tools` it uses (the bundled one, or `hurl.server.path` from your user settings) on `PATH` in new terminals, so `hurl-tools run` and `check` work with nothing to install. `hurl.terminal.addToPath` turns it off.

### Changed
- **Needs VS Code 1.91 or later** (was 1.85), for vscode-languageclient 12. The Hurl Language Server output channel is now a log channel, so it has VS Code's log levels and timestamps. Dependencies are current: esbuild 0.28, ESLint 10 with a flat config (now run in CI), typescript-eslint 8, mocha 12, vsce 4.
- **One Add button.** Requests, Variables & Profiles and Scripts each had their own add icons (two **+** side by side in Variables). Now each has one **+** that opens a drop-down of everything you can add: request file, pull from OpenAPI/Swagger, variable, profile, secret, auth, script hook, project and CI workflow. **Hurl: Add...** offers the same list in the Command Palette. Adds go to the project of the open file, or ask which project when there are several (they used to pick the first one).
- **Get Started walkthrough rewritten**: eight short steps (start a project, send, read the response, test locally and in CI, variables/profiles/secrets, scripts, forms and OpenAPI, cheat sheet), each with a compact page that fits beside the steps, ending in a one-page cheat sheet of keys and syntax. The README opens with a quick start.
- **Responses view** shows only the groups that hold something, and a short how-to with **Run All Requests in Workspace** when nothing has run yet.
- **Plain scripts.** A hook script no longer needs `export function before(ctx)`. A file with no `export` runs top to bottom, with `request`, `response`, `vars`, `secrets`, `cookies`, `steps`, `project`, `hurl`, `test`, `expect` and the rest already in scope; the `# @before`, `# @after` or `# @onError` comment decides when it runs. `bearer.js` is now one line: `request.headers.set("Authorization", `Bearer ${vars.get("token")}`)`. An `@onError` script calls `retry()`, `skip()` or `abort()`, and doing nothing continues. Everything in scope is typed, so completion works with no `@param` line, and using `response` in a `@before` script says why it isn't there. Errors and breakpoints keep the script's own line numbers. **Add Script Hook** and **New Script Hook** write the plain style. Scripts with exports work as before, and a project's `.hurl/jsconfig.json` is updated so each script keeps its own names.

### Fixed
- **`.hurl/settings.json` keeps its indentation.** Adding a variable, profile, auth or CI patterns to a file indented with 2 spaces or tabs nested the new keys at 4 spaces. Edits now follow the file's own indentation and line endings, and a one-line `package.json` gets a one-line change instead of being reformatted.
- **Requests named with `# @name`** show that name in the Testing view (`1. listPeople`, with `GET /People` beside it).
- **New Request File** starts from `GET {{host}}` (or the project's `base`/`base_url`) when the project defines one, instead of `GET https://example.org`.
- **Refactor Preview starts with every change ticked.** With `hurl.sync.previewChanges` on, an API sync listed every file unticked, so Apply alone wrote nothing. Now Apply writes them all, and you untick the ones to skip.
- **Comments in `.hurl/settings.json`.** It opens as JSONC, like VS Code's own settings, and comments, trailing commas and a byte order mark work everywhere: the runner, the language server, the debugger, `hurl-tools check` and the sidebar. They used to fail with "key must be a string".
- **Runs at the same time keep each other's cookies.** Each run used to write the whole project cookie jar at the end, so the last one wiped what the others had set. Runs now write only their own changes, taking turns.
- **Header injection is refused.** A variable whose value holds a line break, used in a header or the request line, would send the text after the break as a header of its own. The run now stops and names the file, line and variable. (Captures taken during a run are Hurl's to check.)
- **`hurl.run()` stays in the workspace.** It runs only `.hurl` files inside the Git repository (else the topmost `.hurl/` level), also through symlinks, so a script can't make the runner read `/etc/passwd` and echo its first line in an error.
- **The debugger survives a malformed message.** Bad JSON, a missing `seq` or a bad header now gets an error response; the session goes on instead of ending.
- **Hurl panels share one editor group.** The request form joins responses, the pipeline and diffs beside the editor, and a panel never opens over the `.hurl` file you are editing.
- **Agent runs through more proxies.** The MCP server's host check now chains to `https://` and `socks5://` proxies too, not just `http://` ones.
- **Debugger Variables with unusual JSON keys.** Response body keys with a dash, space, dot or quote (`content-type`, `first name`) can now be expanded in the Variables pane. JSONPath in the Watch pane and the MCP `select` argument follow RFC 9535 (jsonpath-rust 1.0); Hurl-style filters such as `$.items[?(@.id == 2)]` still work.
- **New projects work on the first Send.** **New Hurl Project** (and `hurl-tools init`) wrote JSONPlaceholder's sample requests (`/posts`, `/users/1`) against whatever base URL you gave, so the first Send failed with a 404. With your own URL the example is now one `GET {{host}}` that passes, and the full sample suite only comes with the JSONPlaceholder default. `host` is written to `.hurl/.env` only (it was also in `settings.json`, which overrode the `.env` value you were told to edit), and `files.patterns` is set so `hurl-tools run` with no arguments runs the project.
- **`{{TOOLS_LOG}}` and other false variables.** The language server offered every `HURL_*` environment variable as a variable (`HURL_TOOLS_LOG` as `{{TOOLS_LOG}}`). Only `HURL_VARIABLE_*` and `HURL_SECRET_*` define variables, as in Hurl.
- **`hurl-tools sync --check`** passes for a project with no API descriptions instead of failing a CI step that checks every project.
- **Agents' `select` with `detail: "summary"`** returned nothing for requests that passed; the selected part now comes back.
- **Workspace hooks and project hooks add up.** A project with its own `scripts.before` (or `after`, `onError`) in `.hurl/settings.json` replaced the workspace's list, so a shared hook such as `auth.js` silently stopped running there. The lists now add up: the workspace's hooks run first, then the project's.
- **Running a whole workspace.** `hurl-tools run` with no files (`files.patterns`) ran every nested project's files with the workspace's settings only, so their hooks, variables and auth were missing ("script not found"). Each project's files now run with that project's settings, as when they are named on the command line.
- **Reports and traces across projects.** `--output` with JUnit, TAP, HTML or JSON, and `--trace`, now work when the files belong to several projects, instead of refusing (`--output`) or keeping only the last project (`--trace`).
- **JUnit and TAP for files with hooks.** These files run request by request, and their reports listed each request, each `hurl.run()` helper call and each failed attempt of a retried request as a test of its own, with temporary file names. They now have one test per file, like Hurl, with retries resolved, hook `test()` failures included and skips marked.
- **Error messages name the real file.** When a `@before` hook changed a request, Hurl's messages pointed at a temporary copy (`/tmp/hurl-runner-…/edited-0-3.hurl:41`). They now name the `.hurl` file and its line.
- **Retried requests no longer print errors.** `hurl-tools run` printed each attempt that an `@onError` script retried as `error:`, even when the retry passed and the run exited with 0. Those attempts now print as `retry: … (attempt 1, retried by fresh-etag.js)` in yellow, and only a request that still fails prints `error:`. The Problems panel skips them too.
- **Console output of retried requests.** `console.log` from a script on an attempt that `@onError` retried was dropped; only the last attempt's output showed.
- **Secrets stay in the keychain when agents are offered Hurl.** The MCP server's definition carried the project's secrets, and VS Code saves those definitions in plain text in its workspace storage. Secrets are now passed only when the server starts, and the next start of VS Code overwrites the saved copy.
- **Set Secret** (Command Palette, **+** menu, walkthrough) records the secret's name in `variables.requiredSecrets`, as adding one in the Variables view does, so `{{name}}` is no longer marked as undefined.
- **New Request File** no longer overwrites a file of the same name; it says the name is taken. It's created beside the open `.hurl` file, or in the project.
- **Add Assert and Capture as Variable** put a new section after the next request's `# @name` and hook comments, so that request lost its name and hooks. The section now goes right after the request it belongs to.
- **Add Assert on a value inside an object or array** wrote `exists` or `count == N` instead of `== <value>`, and on an attribute of an XML or HTML element without children it queried the element's text. Both now check the value you right-clicked.
- **Delete Script works on remotes.** In Remote SSH, Dev Containers, WSL and code-server it failed with "provider does not support it", because a remote has no trash. It now says the file is deleted permanently there, and deletes it. On a local disk without a trash, it asks before deleting permanently.
- A passing run's status-bar message no longer stays up beside a later run's failure.
- **Nearest level wins, for every kind of value.** A project's own `.env` now beats a value in the workspace's `settings.json`, in runs, hooks (`project.variables`) and hovers alike. Before, settings from any level beat `.env` files from every level, so a nested project sent the workspace's value. Hovers name the level of each source (`orders/.hurl/.env`), and an env file that `HURL_ENV` doesn't select (`.env.staging`) ranks last instead of winning.
- **The debugger follows workspace levels.** Debugging a file in a nested project read only that project's `.hurl/`, so values from the workspace (`{{host}}`, shared settings, hooks) were missing. It now loads the levels, env files and settings exactly like a run.
- **Workspace hooks reach projects.** A hook named in a project's file or settings is found in the project's `.hurl/scripts/`, else in the nearest workspace level above. The runner, debugger, language server (completion, go to definition, missing-script errors) and `hurl-tools check` all follow it.
- **Helper files stay out of test runs.** A file that a hook runs with `hurl.run("item.hurl", { vars: { id } })` and that reads one of those variables is a helper: Test Explorer, Run Workspace, Run Folder and `files.patterns` runs leave it out, so a healthy workspace no longer shows it failing. The Requests view marks it "helper · run by loop.js". `_x.hurl` and `# @library` still work.
- **`files.patterns` runs only request files.** `*.hurl` also matched the `.hurl/` folder and run-history folders, so a run tried to run them and failed.
- **No "add a space after the colon" hint on request lines** with a port (`GET http://localhost:8080`).
- **Response viewer buttons and tabs.** Since #28, a syntax error in the viewer's script left every tab (Headers, Asserts, Timings, cURL), Pin, Open in Editor and Save Body dead, and the XML and HTML trees blank. A unit test now parses every webview script.
- **Send Request from a `# @name` or hook comment** sends the request below it, as its CodeLens shows, instead of the one above (or nothing, above the first request). The CLI's `--at-line` no longer runs the whole file for a line before the first request, and ignores `GET …` lines inside ``` bodies.
- **Retried requests in Problems.** A request that an `@onError` handler retried until it passed, or skipped, no longer leaves its failed attempts in the Problems panel.
- **Retried, then skipped.** A request that `@onError` retried and then skipped no longer shows its last failure in Problems.
- **Test Explorer after an exclude is removed.** Removing a `hurl.testing.exclude` glob brings its files back: an older file search could finish last and win.
- **Skipped requests** show a grey "skipped" badge and "Not sent." in the response viewer, not a red "no response".

### Added
- **Request form.** **Edit as Form** (above `[Query]`, `[Form]` and `[Multipart]`, or **Hurl: Edit Request as Form**) shows the request under the cursor as headers, query parameters and a form or multipart body you edit as rows. Each change is one line of the `.hurl` file, so Undo works and comments stay; typing in the file updates the form. It follows the cursor, has **Send**, file pickers for multipart uploads, and a Form/Multipart switch. Schemas add types, descriptions, required marks, drop-downs for enums and booleans, and "+ field" chips for fields not written yet. With a JSON schema, **Insert JSON body** writes the schema snippet into the editor to Tab through. New setting `hurl.form.codeLens`; the language server answers `hurl/requestSchema`.
- **Response viewer redesign.** A summary bar with method, URL, status and reason phrase, time, size and HTTP version, and icon actions (Open in Editor, Save Body, Copy as cURL, Pin). Tabs carry count badges (red for failed asserts), the JSON and XML trees have a filter, headers and captures have copy buttons, cookies show their attributes, timings are a color waterfall, and asserts list failures first. Uses VS Code's codicons and theme colors throughout.
- **Docs:** guide pages for the request form and schemas in the editor, and the redesigned response viewer. The Get Started walkthrough has a step for the form.
- **Query parameters.** A query value in the URL that needs encoding (a space or quote in `{{user}}`) gets a warning and a "Move query parameters to [Query]" quick fix, which is also offered on any request line with a query. The run error explains the fix. `[Query]` suggests and checks parameters from a synced API description (type, enum, range, required). The response viewer has a Query tab. Typing `[Qu` suggests `[Query]`.
- **More hook expectations.** `expect(x).toBeUndefined()`, `toBeGreaterThanOrEqual()` and `toBeLessThanOrEqual()`.
- **Workspaces in Testing and Requests.** Each workspace level is a node, "<name> (workspace)", with its projects nested under it. Running a workspace runs every project with its own settings. The node shows the number of workspace values, and each project shows its profile. Runs started from the editor now appear in Test Results too.
- **Quieter pipeline graph.** At rest it shows the requests, the trunks between them, and folded levels and called files with counts. Hovering lights up a value's whole path, clicking a stub pins it, and a toolbar turns layers on and off.
- **Grouped pipeline graph.** The pipeline draws the workspace levels, the project and the
  file as nested boxes. Each box holds the values it defines, and values flow in their level's
  colour. Files called with `hurl.run` get a box beside the file, with a loop mark. Also:
  - A profile chip switches the profile, and the graph follows it.
  - Hovering lights up a value's lineage, and boxes fold.
  - Everything opens its source on click, and right-click offers **Open in Editor** and
    **Reveal in Explorer**.
  - Copy as Mermaid exports nested subgraphs.
- **Workspaces.** Nested `.hurl/` folders inherit settings, profiles and `.env` files from
  the levels above them, up to the repository root; the nearest level wins, and
  `"inherit": false` makes a project standalone. The runner, the language server
  (completion, undefined-variable checks), hook types and the Variables view (**Inherited
  from …**, overrides marked) all follow it. Scripts get `workspace.variables` and
  `project.scope`. New command: **Hurl: Show Workspace Levels**.
- **Control flow from hooks.** `hurl.run("x.hurl", { vars, key })` runs another file now and
  returns its captures, steps and tests, so loops and conditions are plain JavaScript while
  the runner does the running. `skip()` in a `before` hook leaves a request unsent (skipped in
  Test Explorer); `hurl.stop()` ends the file. `# @onError x.js` (or `scripts.onError`) runs
  when a request fails and returns `retry`, `skip`, `continue` or `abort`, bounded by
  `scripts.maxRetries` and `scripts.maxDepth`. **Hurl: Add Script Hook** offers *When the
  request fails*, `# @onError` completes, and everything is typed (`HurlErrorContext`). The
  trace shows every call, retry and skip under its run-time path.
- **Logs and run traces.** Every `hurl-tools` command logs through one layer, with
  `--log-level off|error|warn|info|debug|trace` (or `HURL_TOOLS_LOG`; JSON lines with
  `HURL_TOOLS_LOG_FORMAT=json`, to a file with `HURL_TOOLS_LOG_FILE`). In VS Code, set
  `hurl.logLevel`. `hurl-tools run --trace run.json` writes the run's ordered trace: each
  step, hook, request change, variable, cookie and secret write (secret names only), and
  error, with its time, step path, `.hurl` line and script. Every recorded run keeps its
  trace in history: **Hurl: Open Run Trace**. The language server no longer writes
  `/tmp/hurl-lsp.log`.
- **Scripts reach everything.** Hooks read the request's headers, query, cookies and body (and
  what Hurl actually sent), the whole response (multi-value headers, cookies, version, timings,
  redirects, certificate, raw bytes), `project.variables.host` with `project.sources`, Hurl's
  built-ins (`hurl.newUuid()`, `newDate()`, `getEnv()`), the run (`run.id`, `os`, `ci`, ...) and
  the project's cookie jar. `before` hooks can change the request's headers, query, body,
  method and URL. Hooks can save variables (`vars.persist`), secrets (`secrets.set`, to the
  keychain) and cookies (`cookies.set/delete/clear`). All of it is typed, with hovers.
- **Cookies persist** in the project's jar `.hurl/cache/cookies.txt`: a login in one file
  serves the others, across runs. `"cookies": { "persist": false }` turns it off.
- Every hook `test()` is recorded, passed ones too: Asserts tab, Test Explorer (as children of
  the request), Output log; failures in Problems.

- **Pipeline and data flow.** The pipeline view now shows the data between requests: captures
  (blue), values set by script hooks (green) and cookies (orange), and each input labelled with
  where it is defined (`.env`, settings, profile, secret, or not defined). Click a node, edge or
  input to jump to its line; tooltips show the last captured values. Mermaid export includes
  the same links. `docs/DATA-FLOW.md` maps every kind of project data: what produces it, what
  reads it, and where it is kept.
- **Run history.** Each run is kept in `.hurl/history/` (the last 10 per file within 50 MB,
  bodies stored once), shown under **Run history** in the Responses view. Compare any two
  responses of a request (**Compare with...**) or two whole runs of a file (**Compare
  Runs...**) in VS Code's diff editor, with JSON, XML and HTML highlighted and status and
  headers on top. Pin a run to keep it, delete one, or **Hurl: Clear Run History** (pinned
  runs stay unless asked). Set `history` in `.hurl/settings.json`; `hurl-tools init` adds
  `.hurl/history/` to `.gitignore`.
- Responses view context menus on every item: run again, open the .hurl file, compare,
  open in editor, delete, pin, and clear on each group.
- **Open in Editor** in the response viewer: the body in a read-only editor in its own
  language (search, fold, outline, **Save As...** for an editable copy). It follows new runs
  of the request unless the response is pinned.
- **Pull from OpenAPI/Swagger** in the Explorer context menu now shows on any JSON or YAML
  file that is an OpenAPI or Swagger description, whatever its name.
- API sync: `headers` on a source (and `hurl-tools sync -H`) for descriptions behind auth,
  with `{{name}}` from the extension's keychain secrets, `HURL_SECRET_<name>` or `.hurl/.env`.
- API sync: the base URL is resolved against the description's URL when its server is relative
  (petstore3's `/api/v3`), server variables take their defaults, and a terminal sync sets
  `host` in `.hurl/.env` when the project has none.
- API sync in multi-API projects: a new API whose `host` is already taken (by the project's
  own requests or another API) gets its own `<name>_host` variable, so its requests never go
  to the wrong server. After a pull, Hurl offers once to store the API's auth variables
  (`{{token}}`, `{{api_key}}`) as secrets.
- API sync names a source from the URL (`petstore3`, `stripe`, `github`) instead of `api` for
  every `openapi.json`, prefers https when a Swagger 2 description lists it, and warns when a
  description has no usable server (Swagger 2 without `host`, files on GitHub raw or a CDN) or
  only plain http, instead of guessing.
- `hurl-tools sync --check` lists the schema files that would change, and exits 2 (not 1) when
  a description can't be read, so CI can tell drift from an unreachable server.
- **Configuration checks.** Problems in a project's own `.hurl/` files show in Problems
  (source "Hurl config"): unknown settings with a did-you-mean quick fix, wrong types,
  missing files (variables files, certificates, scripts, API descriptions), duplicate sync
  sources, a `$schema` that can't be loaded (quick fix: use Hurl's built-in schema),
  malformed or repeated `.env` lines, `.env.<name>` files without a profile, body schemas
  that claim the same requests, and broken schema registry references. New schemas cover
  `.hurl/sync.lock`, `.hurl/schemas/schemas.json` and the `x-` fields of body schemas.
  **Hurl: Check Project Configuration** runs it on demand, `hurl.configCheck.enabled` turns
  it off, and `hurl-tools check` runs the same check in CI (exit 1 on an error).
- **API sync from OpenAPI 3 and Swagger 2.** **Hurl: Pull from OpenAPI/Swagger...** turns a
  description file or URL into one request per operation (path, query, headers, auth, an
  example body, and asserts from the response schema), plus request and response schemas
  and an operation index (`.hurl/schemas/operations.json`). **Hurl: Sync API Schemas**
  refreshes them through the Refactor Preview. Edited requests are kept; upstream changes
  and removed operations show in Problems with quick fixes. Sources live under
  `sync.sources` in `.hurl/settings.json`; `hurl.sync.enabled` turns it off.
- `hurl-tools sync` (`--from`, `--save`, `--check`, `--dry-run --json`, `--accept`,
  `--offline`) for terminals and CI; `.hurl/sync.lock` records what it wrote.
- Response viewer: **Unpin** returns a pinned response to the reusable preview tab.
- **Hurl** sidebar: Requests; Variables & Profiles (add, edit, rename and delete
  variables in settings.json, `.env` files and the keychain; add, switch, rename and
  delete profiles); Scripts (create, attach to a request); Responses (this session and
  the cached last results, compare with the previous response).
- **Hurl: Add CI Workflow...** writes a GitHub Actions workflow, a GitLab CI job or an
  npm `test:api` script that runs a project's requests as tests.
- **Run Folder...**, **Run All Requests in Workspace** and **Rerun Last Request**.
- Cache format 3 (`.hurl/cache/`): each request keeps when it ran, the request as
  sent (URL, headers, query, cookies), the variables it used and where each came
  from, and what its hooks did (variables set, tests, logs, errors; secrets
  redacted). Running one request keeps the latest results of the others.
- Hooks get `steps`: the file's other requests by position or `# @name`, with their latest
  response and captures from this run or the cache. Generated types make
  `steps.<name>.response.json()` complete from the cached body.
- Linux: the bundled binary now runs on glibc 2.28 and later (RHEL/Rocky 8 and 9, Debian
  10+, Ubuntu 20.04+), including Remote-SSH, WSL and Dev Containers on those systems. It
  no longer needs libstdc++ or ICU.
- `xpath "/...` and `header "...` in asserts and captures complete from the cached response,
  like `jsonpath`.
- Test Explorer: "Hurl API tests", nested by project and folder, tagged `@hurl`; only
  files in Hurl projects once one exists; `hurl.testing.include`, `.exclude` and
  `.onlyInProjects`.
- Variables set by hook scripts (`vars.set("name", ...)`) count as defined.
- The response viewer opens on the failed asserts, with the first failure on top.
- **Hurl** view in the Activity Bar: every request in the workspace, grouped by project,
  with its last status and time; send a request or run a file from it.
- **Hurl** output channel logs each request and response (headers, bodies, asserts,
  captures), colorized; `hurl.log.level` and `hurl.log.showOnRun` control it. Test
  Explorer shows the same log in Test Results.
- Failed asserts and run errors appear in the Problems panel on the exact line.
- The Testing view explains Restricted Mode and offers to trust the folder.
- One self-contained `hurl-tools` binary per platform (Windows, macOS, Linux, Alpine)
  with the language server, debug adapter, runner and Hurl 8.1 built in.
- CodeLens (Send, Run to Here, Debug, Copy as cURL) with inline status and timing.
- Test Explorer for files, folders and single requests.
- Response viewer with Body, Headers, Cookies, Timings, Asserts, Captures and cURL tabs.
- Right-click actions: add an assert or capture from a response value, copy its JSONPath.
- Pipeline view of requests and how captures flow between them (exports Mermaid).
- Notebooks: open a `.hurl` file with one runnable cell per request.
- Projects: **Hurl: New Project**, at a repo's root or in a subfolder; multi-root workspaces.
- Profiles per project from `.hurl/settings.json`, picked in the status bar.
- Secrets in the OS keychain (**Hurl: Set Secret**), passed as Hurl secrets and redacted.
- **Hurl: Get Started** walkthrough.
- Run cache in `.hurl/cache/` with each request's last response, and JSONPath
  completion from it; published schemas for settings and cache files.
- JavaScript hooks (`# @before` / `# @after`) run sandboxed on V8, with typed
  IntelliSense for project variables and secrets, and **Hurl: Add Script Hook**.
- Hook comments: completion, missing-script diagnostics, go to definition.
- Debugger steps with hooks, captures and cookies, shows hook output in the Debug
  Console, and stops after the last request so its response can be inspected.
- Breakpoints in JavaScript hooks: VS Code's JavaScript debugger attaches to each hook
  as a child debug session.
- Restricted Mode support: requests, tests, notebooks, scripts and debugging need a
  trusted folder.
- Runs use VS Code's `http.proxy` and `http.noProxy`.
- Remote development (SSH, WSL, Dev Containers, Codespaces).
- Releases include CycloneDX SBOMs, SHA-256 checksums and signed build provenance.
- Response viewer, XML and HTML: a tree where every element, attribute and text value has
  **Add Assert**, **Capture as Variable**, **Copy XPath** and **Copy Value** on right-click,
  with XPath written the way Hurl evaluates it (default namespace as `_:`).
- Response viewer: **Save Body...** for any response (file name from Content-Disposition),
  and a hex view of binary bodies. Notebook cells show image responses.
- Language server: `[Form]` and `[Multipart]` fields complete from a matching schema
  (`x-content-type` form or multipart), with errors for missing required fields and text
  given for a file field; ```` ```json ```` blocks are checked like inline JSON; a warning
  for a `file,` path that does not exist and an error for one outside the file root.
- Language server: `rawbytes` query, `charsetDecode` filter, and the `Subject-Alt-Name`
  and `Value` certificate attributes.

### Fixed
- Hover now shows the value the run uses when a variable is set at several levels: the nearest level's.
- A request skipped by a hook shows as **skipped** in the editor (decoration, log, response
  banner) instead of "error · 0 ms", and doesn't count as a failure.
- `workspace.variables` is filled in hooks (VS Code and CLI) and typed for completion.
- `hurl-tools run apis/pets/pets.hurl` from the repository root uses the nearest `.hurl/`
  for each file, also when the files belong to several projects.
- A `requiredSecrets` entry inherited from the workspace is satisfied by the workspace's
  stored secret.
- Helper files called with `hurl.run` are not tests: name them `_x.hurl` or put
  `# @library` before the first request.
- Tab expands snippets (`assert200` + Tab): `.hurl` files default `editor.tabCompletion`
  to `onlySnippets`.
- The retry log counts attempts correctly, the JSON report records `retries`, onError
  handlers get `canRetry`/`retriesLeft`, the pipeline counts every hook value, and
  `hurl.run` calls are drawn in the pipeline and its Mermaid export.
- `.hurl/.env.local` now overrides `.hurl/.env` in `hurl-tools run`, as documented (the
  files were passed to Hurl in the wrong order).
- In files with hooks, results of earlier requests are kept when one of them was not sent
  (Hurl replaced a report it could not read).
- A failed hook test in `hurl-tools run` now prints like an assert error, with the file and line.
- Secret values a server echoes back are masked in the response `hurl-tools run` prints.
- A secret given as `HURL_SECRET_<name>` no longer fails files with hooks ("can't be reassigned").
- API sync of very large, highly linked descriptions (Stripe) no longer runs out of memory:
  schemas are inlined to a bounded depth and size (Stripe: 1 s and 36 MB, was killed at
  4.7 GB; Kubernetes schemas 39 MB, was 175 MB).
- `hurl-tools init` no longer writes a `verbose` profile with a setting profiles don't
  support.
- Typing `{{` and pressing Enter picks a variable, not a `{{variable}}` snippet.
- API sync applies its changes directly (one edit that Undo reverts). The Refactor Preview,
  where you tick the changes to write, is opt-in (`hurl.sync.previewChanges`), and the log
  reports what was actually applied.
- Generated requests define their path and required parameters in `[Options]`
  (`variable: petId="petId"`), so they run and show no undefined variables out of the box.
- `jsonpath "$.` completes from the API's response schema before the first run.
- Editing a local API description (in VS Code or outside it) rechecks drift right away.
- A request whose operation was removed upstream stays reported (and fails `sync --check`)
  until you delete it.
- `file,` bodies and multipart parts list the project's real files, images and PDFs included.
- The XML tree shows text between child elements (mixed content).
- 28 snippets (`get`, `post`, `put`, `delete`, ...) wrote `{{host}` instead of `{{host}}`;
  every snippet is now expanded and parsed in CI. Snippets are contributed to VS Code, so
  `editor.tabCompletion` expands them with Tab.
- Accepting a completion replaces everything typed for it: `{{ho` or an auto-closed `{{}}`
  gives `{{host}}`, picking another variable inside `{{user}}` replaces it, `user-ag` gives
  `User-Agent: `, `application/js` gives `application/json`, and the `]`, `"` or `}` the
  editor auto-closed is no longer left behind (`[Asserts]]`, a doubled JSON body brace).
- Typing `{{` opens the variable list. Typing a ```` ``` ```` fence no longer adds a second one.
- An empty assert line lists queries (`jsonpath`, `status`, ...) instead of predicates first.
- The language server no longer hangs when many files are saved at once (for example by
  an API sync), which stopped diagnostics, Outline and formatting until a restart.
- Outline and breadcrumbs no longer fail with "Request textDocument/documentSymbol failed"
  while typing (a request's symbol range now always contains its selection).
- A new line after `[Asserts]` or another section header is no longer indented, and a blank
  line under a section header completes that section's keywords (`jsonpath`, `status`, ...).
- Responses, the pipeline and response diffs share one editor group beside the editor
  instead of opening a new column each.
- Compare no longer shows a status-line difference between a cached and a new response.
- Restricted Mode: a blocked run shows one notice instead of two, and the Testing view
  says that runs need a trusted folder.
- Debugging no longer stops at the first request unless `stopOnEntry` is set; it runs to
  the first breakpoint, and a breakpoint anywhere in a request (its comments and hooks
  included) stops there. F5 with no launch.json debugs the open `.hurl` file.
- A file that does not parse shows where and why when debugging starts.
- Results from the cache no longer show as Problems; the Test Results view shows them.
- Snippets no longer pop up inside JSON bodies, asserts or URLs.
- `jsonpath`, `xpath` and `header` completion keep working after the file is edited, and
  show nothing rather than keywords when there is no cached response yet.
- Script files without Hurl types get a hint and an **Add Hurl types** quick fix.
- Requests view nests by folder with file icons and per-file results; empty variable
  layers say how to add one; result decorations stay out of notebook cells.
- Pipeline view: clearer counts and a diagram that fits the panel.
- Debugging a file with a script hook no longer pauses at the first request or skips the
  hooked request's breakpoint: a hook script's breakpoints stay with the JavaScript debugger.
- **Restart Language Server** works after the server failed to start (for example a wrong
  `hurl.server.path`).
- Secret values a server echoes back are masked as `***` in the response viewer, the log,
  the cache and `--json` output, not only in what Hurl prints.
- The Asserts tab shows each assert as written (`jsonpath "$.id" == 42`, status and HTTP
  version told apart) and, on failure, what Hurl found.
- Quick fixes: a misspelled `{{variable}}` offers the likely name or to define it in `.env`,
  settings.json or the keychain; a misspelled predicate offers the right one. A hook script
  without Hurl types shows in Problems with an **Add Hurl types** fix.
- New script names get `.js` added; Add Script Hook names the script after the request's
  `# @name` or the file (`orders-2.after.js`), never a URL segment, and saves the file.
- **Rerun Last Request** follows the request when lines are added above it.
- Deleting a secret that settings.json requires offers to stop requiring it.
- Copy as cURL and runs no longer pass `--connect-timeout 0 --max-redirs 0 --max-time 0`
  when those limits are unset, so Hurl's defaults apply (a redirect-following request
  could stop at the first redirect).
- The Responses view's "Open Response" command no longer shares its id with the command
  VS Code adds to open that view.
- `file,` paths in hover, Go to Definition and completion resolve from the .hurl file's
  folder (or `files.root`), as Hurl does, instead of the project root. `base64,` and `hex,`
  no longer suggest file names.
- Request schemas written by `hurl-tools sync` (`x-method`) now only match their method.

### Changed
- The language for `.hurl/.env*` files is now `hurl-env`, so it never claims (or starts
  the extension for) an app's own `.env` files.
- **Run All Requests in File** (editor title ▷, Ctrl/Cmd+Alt+Enter) runs inside the
  editor: results are recorded, the response viewer opens on the first failure or last
  response, and a summary shows. **Run File in Terminal (Verbose)** keeps Hurl's own
  output.
- Clearer command names, all under the **Hurl** category in the Command Palette.
- Language server messages moved to the **Hurl Language Server** output channel.
- Settings live in `.hurl/settings.json`; `hurl.server.path` replaces the separate
  `hurl.lsp.path`, `hurl.dap.path` and `hurl.runner.path` settings, which are deprecated.
