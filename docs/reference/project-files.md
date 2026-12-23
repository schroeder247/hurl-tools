# The .hurl/ folder

Everything Hurl Tools needs for a project lives in its `.hurl/` folder. Your `.hurl` request
files can sit anywhere below the folder that holds it.

```text
.hurl/
├── settings.json          options, variables, profiles, scripts, sync sources   commit
├── .env                   shared variables                                       commit
├── .env.<name>            variables for HURL_ENV=<name>                          your choice
├── .env.local             your own overrides                                     ignored
├── .gitignore             keeps the per-user files below out of git              commit
├── scripts/               hook scripts (@before, @after, @onError)               commit
├── schemas/
│   ├── settings.schema.json   schema for settings.json                          commit
│   ├── schemas.json           registry of body schemas                          commit
│   ├── request/*.schema.json  body schemas you write                            commit
│   ├── generated/             schemas from API sync                             commit
│   └── operations.json        index of synced operations                        commit
├── generated/             requests from API sync                                 commit
├── sync.lock              what sync wrote, to detect your edits                  commit
├── cache/                 latest result of every request, cookie jar             ignored
├── history/               the last runs of each file, with logs and traces       ignored
├── .env.cache             captures of runs without a profile                     ignored
├── .env.cache.<profile>   captures of runs with that profile                     ignored
├── types/                 generated script types                                 ignored
└── jsconfig.json          lets VS Code type-check scripts                        generated
```

**Commit** everything except the ignored files, and anyone who clones the repo and installs
the extension can run the same requests. The `.gitignore` that **Create Hurl Project** writes
already covers the per-user files. In a project made by hand, a run adds the rule before it
first writes captures.

## What each file is for

| File | Written by | Read by |
|---|---|---|
| `settings.json` | You, or the sidebar's edit commands | Every run, the language server, the config check |
| `.env*` | You, or `vars.persist()` in a script | Every run |
| `scripts/` | You, or **Add Script Hook** | Runs, when a request has a hook |
| `schemas/` | You, or API sync | Completion and body checks |
| `generated/`, `sync.lock` | API sync | You, Test Explorer, the next sync |
| `cache/<file>.hurl.json` | Every run (overwritten) | **Send** (captures), completion from responses, `steps` in scripts, the graph |
| `cache/cookies.txt`, `cache/cookies.origins`; `cache/cookies.<profile>.txt` and `.origins` with a profile | Every run, the Cookies view | The next request, in any file of the project with the same profile; what set each cookie |
| `history/` | Every run (last 10 per file) | Run history, the Log tab, compare, traces |
| `types/`, `jsconfig.json` | The extension | VS Code's JavaScript IntelliSense in scripts |

Each JSON file has a published schema, so it gets completion and checks in VS Code, and
`hurl-tools check` validates the whole folder in CI. Problems show as **Hurl config**.

## Cache and history are never edited

The cache holds only the latest result per request, and history holds the last runs. Apart from
the [cookies](../guide/responses.md#cookies), both are read-only from the editor: **Open in Editor** shows them as read-only documents, with
**Save As...** for an editable copy. Clear them with **Hurl: Clear Response Cache** and
**Hurl: Clear Run History**.

For how values move between these files during a run, see
[How data flows](../DATA-FLOW.md).
