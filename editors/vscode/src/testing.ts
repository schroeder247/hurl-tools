import * as path from 'path';
import * as vscode from 'vscode';
import { entryLabel, parseEntries } from './model';
import { formatRun, gist } from './logFormat';
import { logOptions } from './log';
import { findHurlFiles, isLibraryFile, onFoldersChange } from './discovery';
import { calledHelpers } from './helpers';
import { entryFailed, firstError, HurlEntryResult, projectRoot, ResultStore, runHurl, RunResult, WholeRun } from './run';
import { inheritedLevels, levelValueCount } from './project';
import { ToolCommand } from './server';
import { ensureTrusted, RESTRICTED_MESSAGE } from './trust';

/** Shown next to each project in the Testing view while the folder is not trusted. */
const UNTRUSTED = 'Restricted Mode: trust this folder to run';

/** An assert's message with what was wrong first: the editor shows one line of it. */
function assertText(message?: string): string {
    return message?.includes('\n') ? `${gist(message)}\n\n${message}` : message ?? 'Assert failed';
}

/** Orders paths folder by folder, as `hurl-tools run` does. */
function byPath(a: string, b: string): number {
    const [x, y] = [a.split(path.sep), b.split(path.sep)];
    const i = x.findIndex((part, n) => part !== y[n]);
    return i < 0 ? x.length - y.length : y[i] === undefined || x[i] > y[i] ? 1 : -1;
}

/** What a test item stands for. Files and entries are the runnable units. */
type Kind = 'workspace' | 'project' | 'folder' | 'file' | 'entry';
const TAG = new vscode.TestTag('hurl');

/**
 * Test Explorer integration, as "Hurl API tests": the workspace levels (folders with a
 * `.hurl/` above a project), each Hurl project under them, its folders, its .hurl files
 * and every request in them. Running a workspace runs every project in it, each with its
 * own settings. Runs started from the editor show in Test Results too. Items are tagged `hurl`, so `@hurl` filters
 * them from (or `!@hurl` hides them among) the app's own tests. Failed asserts show
 * inline at their line.
 */
export class HurlTestController implements vscode.Disposable {
    readonly controller: vscode.TestController;
    private readonly disposables: vscode.Disposable[] = [];
    private readonly kinds = new WeakMap<vscode.TestItem, Kind>();
    /** File items by URI string, wherever they sit in the tree. */
    private readonly files = new Map<string, vscode.TestItem>();
    /** Project items, with one of their files and the folder shown next to them. */
    private readonly projects = new Map<vscode.TestItem, { file: string; folder: string }>();
    private discovered: Promise<void> | undefined;
    private timer: NodeJS.Timeout | undefined;
    /** Workspace levels: folders with a `.hurl/` that some project inherits from. */
    private levels = new Set<string>();
    /** Helper files that hooks run with `hurl.run(file, { vars })`, and who calls them. */
    private helpers = new Map<string, string[]>();
    /** Runs this controller started; any other recorded run came from the editor. */
    private readonly own = new WeakSet<RunResult>();

    constructor(
        private readonly tool: () => ToolCommand,
        private readonly store: ResultStore,
        private readonly profile: (file: string) => string | undefined,
        profileChanged: vscode.Event<unknown>
    ) {
        const c = vscode.tests.createTestController('hurl', 'Hurl API tests');
        this.controller = c;

        c.resolveHandler = async (item) => {
            if (!item) {
                await this.ensureDiscovered();
            }
        };
        c.refreshHandler = () => this.rediscover();

        c.createRunProfile('Run', vscode.TestRunProfileKind.Run, (req, token) => this.run(req, token), true, TAG);
        c.createRunProfile('Debug', vscode.TestRunProfileKind.Debug, (req) => this.debug(req), true, TAG);

        const watcher = vscode.workspace.createFileSystemWatcher('**/{*.hurl,.hurl}');
        // A script that starts or stops calling a file with `hurl.run` changes what is a test.
        const scripts = vscode.workspace.createFileSystemWatcher('**/.hurl/scripts/**/*.{js,mjs}');
        this.disposables.push(
            watcher,
            scripts,
            scripts.onDidCreate(() => this.rediscoverSoon()),
            scripts.onDidChange(() => this.rediscoverSoon()),
            scripts.onDidDelete(() => this.rediscoverSoon()),
            watcher.onDidCreate(() => this.rediscoverSoon()),
            watcher.onDidDelete(() => this.rediscoverSoon()),
            onFoldersChange(() => this.rediscoverSoon()),
            watcher.onDidChange((uri) => void this.refreshFile(uri)),
            vscode.workspace.onDidChangeWorkspaceFolders(() => this.rediscoverSoon()),
            vscode.workspace.onDidGrantWorkspaceTrust(() => this.rediscoverSoon()),
            vscode.workspace.onDidChangeConfiguration((e) => {
                if (e.affectsConfiguration('hurl.testing') || e.affectsConfiguration('files.exclude') || e.affectsConfiguration('search.exclude')) {
                    this.rediscoverSoon();
                }
            }),
            vscode.workspace.onDidChangeTextDocument((e) => {
                const item = this.files.get(e.document.uri.toString());
                if (item) {
                    this.updateFromText(item, e.document.getText());
                }
            }),
            profileChanged(() => {
                for (const [id, file] of this.projects) {
                    this.describeProject(id, file);
                }
            }),
            store.onDidRecord((r) => {
                if (!this.own.has(r)) {
                    void this.recordEditorRun(r);
                }
            })
        );
    }

    /** Finds the tests once; commands that use them (Run Folder) wait for it. */
    ensureDiscovered(): Promise<void> {
        this.discovered ??= this.discover();
        return this.discovered;
    }

    private rediscover(): Promise<void> {
        this.discovered = this.discover();
        return this.discovered;
    }

    private generation = 0;

    private rediscoverSoon(): void {
        if (!this.discovered) {
            return; // Not discovered yet: the first discovery will see the change.
        }
        clearTimeout(this.timer);
        this.timer = setTimeout(() => void this.rediscover(), 300);
    }

    private async discover(): Promise<void> {
        // Settings can change while a search runs: only the newest discovery fills the tree,
        // or an older search (an exclude just removed) can finish last and win.
        const generation = ++this.generation;
        // Library files (`_x.hurl`, `# @library`) and helpers that hooks call with
        // `hurl.run(file, { vars })` are run by hooks, not as tests.
        const found = await findHurlFiles();
        if (generation !== this.generation) {
            return;
        }
        this.helpers = calledHelpers(found.map((u) => u.fsPath), { rootOf: (f) => projectRoot(f), levelsOf: inheritedLevels });
        const uris = found.filter((u) => !isLibraryFile(u.fsPath) && !this.helpers.has(path.resolve(u.fsPath)));
        this.controller.items.replace([]);
        this.files.clear();
        this.projects.clear();
        // Folders other projects inherit from are workspaces, even when they are projects too.
        this.levels = new Set(uris.flatMap((u) => inheritedLevels(projectRoot(u.fsPath))));
        await Promise.all(uris.map(async (uri) => {
            const item = this.fileItem(uri);
            await this.refreshFile(uri, item);
        }));
    }

    private async refreshFile(uri: vscode.Uri, item = this.files.get(uri.toString())): Promise<void> {
        if (!item) {
            return;
        }
        const open = vscode.workspace.textDocuments.find((d) => d.uri.toString() === uri.toString());
        const text = open ? open.getText() : Buffer.from(await vscode.workspace.fs.readFile(uri)).toString('utf8');
        if (isLibraryFile(uri.fsPath, text) || this.helpers.has(path.resolve(uri.fsPath))) {
            // It just became a library: it is no longer a test.
            if (item.parent) {
                item.parent.children.delete(item.id);
            } else {
                this.controller.items.delete(item.id);
            }
            this.files.delete(uri.toString());
            return;
        }
        this.updateFromText(item, text);
    }

    private make(id: string, label: string, uri: vscode.Uri | undefined, kind: Kind): vscode.TestItem {
        const item = this.controller.createTestItem(id, label, uri);
        item.tags = [TAG];
        this.kinds.set(item, kind);
        return item;
    }

    /** The file's item, under its project and folder items, creating what is missing. */
    private fileItem(uri: vscode.Uri): vscode.TestItem {
        const existing = this.files.get(uri.toString());
        if (existing) {
            return existing;
        }
        const root = projectRoot(uri.fsPath);
        const folder = vscode.workspace.getWorkspaceFolder(uri);
        const projectName = folder && folder.uri.fsPath === root ? folder.name : path.basename(root);
        // Workspace levels above the project, outermost first, each holding the next.
        let into = this.controller.items;
        // A project that is itself a workspace level sits inside its own workspace node.
        for (const level of [...inheritedLevels(root), ...(this.levels.has(root) ? [root] : [])]) {
            const id = `workspace:${level}`;
            const ws = this.child(into, id, () => {
                const w = this.make(id, `${path.basename(level)} (workspace)`, vscode.Uri.file(level), 'workspace');
                const n = levelValueCount(level);
                w.description = vscode.workspace.isTrusted ? (n ? `${n} workspace value${n === 1 ? '' : 's'}` : undefined) : UNTRUSTED;
                w.sortText = `0${level}`;
                return w;
            });
            into = ws.children;
        }
        let parent = this.child(into, `project:${root}`, () => {
            const p = this.make(`project:${root}`, projectName, vscode.Uri.file(root), 'project');
            const rel = folder ? path.relative(folder.uri.fsPath, root) : '';
            const nested = into !== this.controller.items;
            const at = { file: uri.fsPath, folder: rel && !rel.startsWith('..') && !nested ? rel : '' };
            this.projects.set(p, at);
            this.describeProject(p, at);
            return p;
        });
        const dirs = path.relative(root, path.dirname(uri.fsPath)).split(path.sep).filter((d) => d && d !== '.');
        let dir = root;
        for (const d of dirs) {
            dir = path.join(dir, d);
            const id = `folder:${dir}`;
            const at = dir;
            parent = this.child(parent.children, id, () => this.make(id, d, vscode.Uri.file(at), 'folder'));
        }
        const file = this.make(uri.toString(), path.basename(uri.fsPath), uri, 'file');
        parent.children.add(file);
        this.files.set(uri.toString(), file);
        return file;
    }

    /** A project's folder and profile, next to its name. */
    private describeProject(item: vscode.TestItem, at: { file: string; folder: string }): void {
        const profile = this.profile(at.file);
        const parts = [at.folder, profile ? `profile ${profile}` : ''].filter(Boolean);
        item.description = vscode.workspace.isTrusted ? parts.join(' · ') || undefined : UNTRUSTED;
    }

    private child(collection: vscode.TestItemCollection, id: string, create: () => vscode.TestItem): vscode.TestItem {
        let item = collection.get(id);
        if (!item) {
            item = create();
            collection.add(item);
        }
        return item;
    }

    private updateFromText(file: vscode.TestItem, text: string): void {
        const uri = file.uri!;
        const children: vscode.TestItem[] = [];
        for (const e of parseEntries(text)) {
            const child = this.make(`${uri.toString()}#${e.index}`, `${e.index}. ${e.name ?? entryLabel(e)}`, uri, 'entry');
            if (e.name) {
                child.description = entryLabel(e);
            }
            child.range = new vscode.Range(e.line, 0, e.endLine, 0);
            child.sortText = String(e.index).padStart(5, '0');
            children.push(child);
        }
        file.children.replace(children);
    }

    /** File items at or below `folder` (a directory path). */
    async filesUnder(folder: string): Promise<vscode.TestItem[]> {
        await this.ensureDiscovered();
        return [...this.files.values()].filter((i) => i.uri!.fsPath.startsWith(folder.endsWith(path.sep) ? folder : folder + path.sep));
    }

    /** The tree as text, down to files: `label · description`, two spaces per level. */
    async tree(): Promise<string> {
        await this.ensureDiscovered();
        const out: string[] = [];
        const walk = (items: vscode.TestItemCollection, depth: number) => {
            const list: vscode.TestItem[] = [];
            items.forEach((i) => list.push(i));
            for (const i of list.sort((a, b) => (a.sortText ?? a.label).localeCompare(b.sortText ?? b.label))) {
                out.push(`${'  '.repeat(depth)}${i.label}${i.description ? ` · ${i.description}` : ''}`);
                if (this.kinds.get(i) !== 'file') {
                    walk(i.children, depth + 1);
                }
            }
        };
        walk(this.controller.items, 0);
        return out.join('\n');
    }

    /** Every file item. */
    /** The scripts that run `file` with `hurl.run`, when it is a helper and not a test. */
    calledBy(file: string): string[] | undefined {
        return this.helpers.get(path.resolve(file));
    }

    async allFiles(): Promise<vscode.TestItem[]> {
        await this.ensureDiscovered();
        return [...this.files.values()];
    }

    /** Groups requested tests by file: whole files run fully, single entries run up to the last one asked for. */
    private plan(request: vscode.TestRunRequest): Map<vscode.TestItem, vscode.TestItem[] | 'all'> {
        const plan = new Map<vscode.TestItem, vscode.TestItem[] | 'all'>();
        const excluded = new Set(request.exclude ?? []);
        const visit = (item: vscode.TestItem) => {
            if (excluded.has(item)) {
                return;
            }
            const kind = this.kinds.get(item);
            if (kind === 'workspace' || kind === 'project' || kind === 'folder') {
                item.children.forEach(visit);
            } else if (kind === 'file') {
                plan.set(item, 'all');
            } else if (kind === 'entry' && item.parent) {
                const current = plan.get(item.parent);
                if (current !== 'all') {
                    plan.set(item.parent, [...(current ?? []), item]);
                }
            }
        };
        if (request.include) {
            request.include.forEach(visit);
        } else {
            this.controller.items.forEach(visit);
        }
        return plan;
    }

    /**
     * Whether `request` is for a folder, a project or everything, not for files or requests
     * someone picked (or that failed, with Rerun Failed Tests).
     */
    private isWhole(request: vscode.TestRunRequest): boolean {
        return !request.include || request.include.some((i) => !['file', 'entry'].includes(this.kinds.get(i) ?? 'entry'));
    }

    /**
     * Runs `request`. `whole`: it is a run of a folder or project ({@link WholeRun}), also
     * when it lists the files.
     */
    async run(request: vscode.TestRunRequest, token: vscode.CancellationToken, whole = this.isWhole(request)): Promise<void> {
        const run = this.controller.createTestRun(request);
        let plan = this.plan(request);
        const start = whole && vscode.workspace.isTrusted ? new WholeRun() : undefined;
        if (whole) {
            // The order of `hurl-tools run`, as one file can need what another captures.
            plan = new Map([...plan].sort(([a], [b]) => byPath(a.uri!.fsPath, b.uri!.fsPath)));
        }
        // A run started by a command (Run Folder) has no token of its own: the Testing
        // view's Stop reaches it through the test run.
        const stop = new vscode.CancellationTokenSource();
        const subs = [token.onCancellationRequested(() => stop.cancel()), run.token.onCancellationRequested(() => stop.cancel()), stop];
        if (token.isCancellationRequested) {
            stop.cancel();
        }
        try {
            await this.runPlan(run, plan, stop.token, start?.dir);
        } finally {
            run.end();
            subs.forEach((s) => s.dispose());
            start?.dispose();
        }
    }

    private async runPlan(run: vscode.TestRun, plan: Map<vscode.TestItem, vscode.TestItem[] | 'all'>, token: vscode.CancellationToken, whole?: string): Promise<void> {
        if (!vscode.workspace.isTrusted) {
            // One notice for the whole run, not one per file.
            void ensureTrusted();
            const msg = new vscode.TestMessage(RESTRICTED_MESSAGE);
            for (const [file, wanted] of plan) {
                const entries: vscode.TestItem[] = [];
                file.children.forEach((c) => entries.push(c));
                (wanted === 'all' ? entries : wanted).forEach((t) => run.errored(t, msg));
                run.errored(file, msg);
            }
            return;
        }
        for (const [file, wanted] of plan) {
            if (token.isCancellationRequested) {
                break;
            }
            const entries: vscode.TestItem[] = [];
            file.children.forEach((c) => entries.push(c));
            const targets = wanted === 'all' ? entries : wanted;
            targets.forEach((t) => run.started(t));
            run.started(file);

            // Run through the last requested entry, so earlier captures are available.
            const lastLine = Math.max(...targets.map((t) => (t.range?.start.line ?? 0) + 1));
            let result: RunResult;
            try {
                const doc = vscode.workspace.textDocuments.find((d) => d.uri.toString() === file.uri!.toString());
                await doc?.save();
                result = await runHurl(this.tool(), file.uri!.fsPath, {
                    toLine: wanted === 'all' ? undefined : lastLine,
                    profile: this.profile(file.uri!.fsPath),
                    whole
                }, token);
            } catch (e) {
                const msg = new vscode.TestMessage(`Could not start hurl-tools: ${e instanceof Error ? e.message : e}`);
                targets.forEach((t) => run.errored(t, msg));
                run.errored(file, msg);
                continue;
            }
            if (result.cancelled) {
                [...targets, file].forEach((t) => run.skipped(t));
                break;
            }
            this.own.add(result);
            this.store.record(result);
            // The same request and response log as the Hurl output channel, in Test Results.
            run.appendOutput(formatRun(result, path.basename(file.uri!.fsPath), logOptions()).replace(/\r?\n/g, '\r\n'), undefined, file);
            this.report(run, file, targets, result);
        }
    }

    /** A run started from the editor (Run File, a CodeLens): its results go to Test Results too. */
    private async recordEditorRun(result: RunResult): Promise<void> {
        await this.ensureDiscovered();
        for (const f of result.files) {
            const uri = vscode.Uri.file(path.resolve(path.dirname(result.file), f.filename));
            const file = this.files.get(uri.toString());
            if (!file) {
                continue;
            }
            const ran = new Set(f.entries.map((e) => e.line));
            // A run of the whole file (or up to a line) also covers the requests it didn't reach.
            const upTo = result.ran && result.ran.atLine === undefined ? result.ran.toLine ?? Infinity : -1;
            const targets: vscode.TestItem[] = [];
            file.children.forEach((c) => {
                const line1 = (c.range?.start.line ?? -1) + 1;
                if (ran.has(line1) || (line1 > 0 && line1 <= upTo)) {
                    targets.push(c);
                }
            });
            const run = this.controller.createTestRun(new vscode.TestRunRequest([file]), `${result.outside ? 'Terminal run' : 'Editor run'}: ${path.basename(uri.fsPath)}`, true);
            targets.forEach((t) => run.started(t));
            run.appendOutput(formatRun({ ...result, files: [f] }, path.basename(uri.fsPath), logOptions()).replace(/\r?\n/g, '\r\n'), undefined, file);
            this.report(run, file, targets, { ...result, files: [f] });
            run.end();
        }
    }

    /** A script hook's `test()` calls, passed or failed, as children of their request. */
    private reportHookTests(run: vscode.TestRun, parent: vscode.TestItem, uri: vscode.Uri, entry: HurlEntryResult): void {
        for (const a of entry.asserts.filter((x) => x.test !== undefined)) {
            const id = `${parent.id}#test:${a.test}`;
            let item = parent.children.get(id);
            if (!item) {
                item = this.controller.createTestItem(id, `test: ${a.test}`, uri);
                item.range = new vscode.Range(a.line - 1, 0, a.line - 1, 0);
                parent.children.add(item);
            }
            if (a.success) {
                run.passed(item);
            } else {
                const m = new vscode.TestMessage(a.message ?? 'Hook test failed');
                m.location = new vscode.Location(uri, new vscode.Position(Math.max(a.line - 1, 0), 0));
                run.failed(item, m);
            }
        }
    }

    private report(run: vscode.TestRun, file: vscode.TestItem, targets: vscode.TestItem[], result: RunResult): void {
        const uri = file.uri!;
        const byLine = new Map<number, HurlEntryResult>();
        for (const f of result.files) {
            for (const e of f.entries) {
                byLine.set(e.line, e);
            }
        }
        let anyFailed = false;
        for (const t of targets) {
            const line1 = (t.range?.start.line ?? 0) + 1;
            const entry = byLine.get(line1);
            if (!entry) {
                // Hurl stopped before this entry: an earlier request failed (the entry is
                // skipped, not failed), or a parse or runtime error stopped the whole run.
                if (result.exitCode === 0) {
                    // The run passed without it: `skip: true` or `repeat: 0` in its [Options].
                    run.appendOutput(`Skipped line ${line1} by its [Options]\r\n`, new vscode.Location(uri, new vscode.Position(line1 - 1, 0)), t);
                    run.skipped(t);
                    continue;
                }
                if (byLine.size > 0 && [...byLine.values()].some(entryFailed)) {
                    run.appendOutput(`Not run (line ${line1}): an earlier request failed\r\n`, new vscode.Location(uri, new vscode.Position(line1 - 1, 0)), t);
                    run.skipped(t);
                    continue;
                }
                const msg = new vscode.TestMessage(firstError(result.stderr) ?? 'Entry did not run');
                msg.location = new vscode.Location(uri, new vscode.Position(line1 - 1, 0));
                run.errored(t, msg);
                anyFailed = true;
                continue;
            }
            this.reportHookTests(run, t, uri, entry);
            if (entry.skipped) {
                run.appendOutput(`Skipped line ${line1}: ${entry.skipped}\r\n`, new vscode.Location(uri, new vscode.Position(line1 - 1, 0)), t);
                run.skipped(t);
                continue;
            }
            const failures = entry.asserts.filter((a) => !a.success);
            const duration = entry.time;
            if (failures.length === 0 && entry.calls.length > 0) {
                run.passed(t, duration);
                continue;
            }
            anyFailed = true;
            const messages = failures.map((a) => {
                const m = new vscode.TestMessage(assertText(a.message));
                m.location = new vscode.Location(uri, new vscode.Position(Math.max(a.line - 1, 0), 0));
                return m;
            });
            if (messages.length === 0) {
                const m = new vscode.TestMessage(firstError(result.stderr) ?? 'Request failed');
                m.location = new vscode.Location(uri, new vscode.Position(line1 - 1, 0));
                messages.push(m);
                run.errored(t, messages, duration);
            } else {
                run.failed(t, messages, duration);
            }
        }
        if (anyFailed) {
            run.failed(file, new vscode.TestMessage('One or more entries failed'));
        } else {
            run.passed(file, result.files[0]?.time);
        }
    }

    private async debug(request: vscode.TestRunRequest): Promise<void> {
        const plan = this.plan(request);
        for (const [file, wanted] of plan) {
            const first = wanted === 'all' ? undefined : Math.min(...wanted.map((t) => t.range?.start.line ?? 0));
            const folder = vscode.workspace.getWorkspaceFolder(file.uri!);
            await vscode.debug.startDebugging(folder, {
                type: 'hurl',
                request: 'launch',
                name: `Debug ${path.basename(file.uri!.fsPath)}`,
                program: file.uri!.fsPath,
                profile: this.profile(file.uri!.fsPath),
                // One request: the ones before it run, and it stops there.
                ...(first === undefined ? {} : { stopAtLine: first + 1 })
            });
            break; // One debug session at a time.
        }
    }

    dispose(): void {
        clearTimeout(this.timer);
        this.disposables.forEach((d) => d.dispose());
        this.controller.dispose();
    }
}
