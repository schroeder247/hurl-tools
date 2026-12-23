import { execFile } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { setDotenv } from './projectEdit';
import { collectVariables } from './scripts';
import { ToolCommand } from './server';
import { editText, findProjects, readText } from './sidebar';
import {
    changeLabel, errorSource, Finding, findings, hasWrites, isLocal, isValidSourceName, looksLikeSpec, nameFrom,
    parsePlan, pendingBySource, readSources, serverFor, sourceSpan, summary, SyncPlan, SyncSource, withSource, writes
} from './syncPlan';
import { runEnvironment } from './run';
import { ensureTrusted, RESTRICTED_SYNC_MESSAGE } from './trust';

const SOURCE = 'Hurl sync';
const UPSTREAM = 'hurl-sync-upstream';
const settingsFile = (root: string) => path.join(root, '.hurl', 'settings.json');
const enabled = () => vscode.workspace.getConfiguration('hurl.sync').get<boolean>('enabled', true);

/** Arguments of `hurl.sync.run` when a quick fix starts it. */
interface SyncArgs {
    root?: string;
    /** Requests whose local version wins over an upstream change. */
    accept?: string[];
}

interface ProjectState {
    /** Findings per source, so a background check of local files keeps those of URL sources. */
    findings: Map<string, Finding[]>;
    pending: Map<string, { create: number; update: number }>;
    errors: Map<string, string>;
}

/**
 * API description sync in the editor: "Hurl: Pull from OpenAPI/Swagger..." and "Hurl: Sync
 * API Schemas" run `hurl-tools sync --dry-run --json` and apply its plan as one
 * WorkspaceEdit that Undo reverts (and the Refactor Preview shows, when hurl.sync.previewChanges is on). Requests that changed upstream
 * after a local edit, or left the description, show in Problems with quick fixes. Local
 * description files are checked in the background (no network, no commands).
 */
/** The real path, with symlinks resolved (macOS /var vs /private/var), or the path itself. */
function real(p: string): string {
    try {
        return fs.realpathSync.native(p);
    } catch {
        return p;
    }
}

/** A file name under .hurl/ that never exists: the entry that makes VS Code open the Refactor Preview. */
const PREVIEW_MARKER = '.sync-preview-never-exists';

export class ApiSync implements vscode.Disposable, vscode.CodeActionProvider, vscode.TextDocumentContentProvider {
    static readonly kinds = [vscode.CodeActionKind.QuickFix];
    private readonly diagnostics = vscode.languages.createDiagnosticCollection('hurl-sync');
    private readonly state = new Map<string, ProjectState>();
    /** Request file → its finding, for quick fixes and the upstream view. */
    private readonly byFile = new Map<string, { root: string; finding: Finding }>();
    private readonly timers = new Map<string, NodeJS.Timeout>();
    private readonly disposables: vscode.Disposable[] = [];
    /** OpenAPI/Swagger files in the workspace, by content, for the Explorer's "Pull from OpenAPI/Swagger". */
    private readonly specFiles = new Set<string>();
    private specTimer: NodeJS.Timeout | undefined;

    constructor(private readonly tool: () => ToolCommand, private readonly log: vscode.OutputChannel) {
        const watcher = vscode.workspace.createFileSystemWatcher('**/.hurl/{settings.json,sync.lock}');
        const onFile = (u: vscode.Uri) => this.schedule(path.dirname(path.dirname(u.fsPath)));
        // Local API descriptions, changed in the editor or by another tool (git pull, a build).
        const specs = vscode.workspace.createFileSystemWatcher('**/*.{json,yaml,yml}');
        const ignored = (u: vscode.Uri) => /[\\/](node_modules|\.git)[\\/]/.test(u.fsPath);
        const onSpec = (u: vscode.Uri) => {
            if (!ignored(u)) {
                this.noteSpec(u.fsPath);
                this.onSaved(u.fsPath);
            }
        };
        this.disposables.push(
            this.diagnostics,
            watcher, watcher.onDidChange(onFile), watcher.onDidCreate(onFile), watcher.onDidDelete(onFile),
            specs, specs.onDidChange(onSpec), specs.onDidDelete(onSpec), specs.onDidCreate((u) => !ignored(u) && this.noteSpec(u.fsPath)),
            vscode.workspace.onDidSaveTextDocument((d) => this.onSaved(d.uri.fsPath)),
            vscode.workspace.onDidChangeConfiguration((e) => e.affectsConfiguration('hurl.sync.enabled') && this.checkAll()),
            vscode.workspace.registerTextDocumentContentProvider(UPSTREAM, this),
            vscode.languages.registerCodeActionsProvider([{ language: 'hurl', scheme: 'file' }, { pattern: '**/.hurl/settings.json' }], this, { providedCodeActionKinds: ApiSync.kinds }),
            vscode.commands.registerCommand('hurl.sync.run', (args?: SyncArgs) => this.sync(args)),
            vscode.commands.registerCommand('hurl.sync.pull', (arg?: unknown) => this.pull(arg))
        );
        setTimeout(() => this.checkAll(), 2000);
        void this.findSpecs();
    }

    /** Finds the API descriptions in the workspace by what they say, not what they are called. */
    private async findSpecs(): Promise<void> {
        for (const u of await vscode.workspace.findFiles('**/*.{json,yaml,yml}', '{**/node_modules/**,**/.git/**}', 5000)) {
            if (looksLikeSpec(head(u.fsPath))) {
                this.specFiles.add(u.fsPath);
            }
        }
        this.publishSpecs();
    }

    private noteSpec(file: string): void {
        const was = this.specFiles.has(file);
        const is = fs.existsSync(file) && looksLikeSpec(head(file));
        if (was !== is) {
            if (is) {
                this.specFiles.add(file);
            } else {
                this.specFiles.delete(file);
            }
            clearTimeout(this.specTimer);
            this.specTimer = setTimeout(() => this.publishSpecs(), 300);
        }
    }

    private publishSpecs(): void {
        void vscode.commands.executeCommand('setContext', 'hurl.apiDescriptions', [...this.specFiles]);
    }

    dispose(): void {
        clearTimeout(this.specTimer);
        this.timers.forEach((t) => clearTimeout(t));
        this.disposables.forEach((d) => d.dispose());
    }

    // ---- Commands ----

    /** "Hurl: Pull from OpenAPI/Swagger...": adds a description as a source and generates its requests. */
    async pull(arg?: unknown): Promise<boolean> {
        if (!(await ensureTrusted(RESTRICTED_SYNC_MESSAGE))) {
            return false;
        }
        const root = await this.pickRoot(false, arg instanceof vscode.Uri ? arg.fsPath : undefined);
        if (!root) {
            return false;
        }
        const from = await this.pickDescription(root, arg instanceof vscode.Uri && fs.statSync(arg.fsPath).isFile() ? arg.fsPath : undefined);
        if (!from) {
            return false;
        }
        const existing = readSources(readText(settingsFile(root)));
        const name = await vscode.window.showInputBox({
            title: 'Pull from OpenAPI/Swagger: name',
            prompt: 'Short name for this API: requests go to .hurl/generated/<name>.',
            value: existing.find((s) => s.from === from)?.name ?? nameFrom(from),
            validateInput: (v) => (isValidSourceName(v) ? undefined : 'Use letters, digits, - and _ only.')
        });
        if (!name) {
            return false;
        }
        const plan = await this.plan(root, ['--from', from, '--name', name], `Reading ${from}`);
        if (!plan) {
            return false;
        }
        if (plan.errors.some((e) => errorSource(e) === name)) {
            this.reportErrors(plan);
            return false;
        }
        const settings = settingsFile(root);
        const before = readText(settings);
        const info = plan.sources?.find((s) => s.name === name);
        const source: SyncSource = { ...existing.find((s) => s.name === name), name, from };
        // A new API whose `host` is taken gets its own variable, so it never calls another API.
        if (info?.hostVariable && info.hostVariable !== 'host' && !source.hostVariable) {
            source.hostVariable = info.hostVariable;
        }
        const applied = await this.apply(root, plan, `Pull ${name}`, { file: settings, text: withSource(before, source) });
        if (!applied) {
            return false;
        }
        this.publish(root, plan, undefined);
        const count = plan.changes.filter((c) => c.source === name && c.operation).length;
        void vscode.window.setStatusBarMessage(`Hurl: pulled ${name}, ${count} request${count === 1 ? '' : 's'} (${summary(plan)})`, 8000);
        for (const w of plan.warnings ?? []) {
            this.log.appendLine(`warning: ${w}`);
        }
        const warning = (plan.warnings ?? []).find((w) => errorSource(w) === name);
        if (warning) {
            void vscode.window.showWarningMessage(warning.replace(/^[^:]+:\s*/, `${name}: `));
        } else {
            await this.offerHost(root, name);
        }
        await this.offerSecrets(root, info?.authVariables ?? []);
        const first = plan.changes.find((c) => c.source === name && c.action === 'create');
        if (first) {
            await vscode.commands.executeCommand('revealInExplorer', vscode.Uri.file(path.join(root, first.path)));
        }
        return true;
    }

    /** "Hurl: Sync API Schemas": refreshes the requests of every configured source. */
    async sync(args?: SyncArgs): Promise<boolean> {
        const root = args?.root ?? await this.pickRoot(true);
        if (!root) {
            return false;
        }
        const sources = readSources(readText(settingsFile(root)));
        if (!sources.length) {
            const pull = 'Pull from OpenAPI/Swagger...';
            if (await vscode.window.showInformationMessage('This project has no API descriptions to sync yet.', pull) === pull) {
                return this.pull();
            }
            return false;
        }
        if (!(await ensureTrusted(RESTRICTED_SYNC_MESSAGE))) {
            return false;
        }
        const accept = (args?.accept ?? []).flatMap((a) => ['--accept', a]);
        const plan = await this.plan(root, accept, `Syncing ${sources.map((s) => s.name).join(', ')}`);
        if (!plan) {
            return false;
        }
        this.reportErrors(plan);
        if (hasWrites(plan) || accept.length) {
            if (!(await this.apply(root, plan, 'Sync API schemas'))) {
                return false;
            }
        }
        this.publish(root, plan, undefined);
        const review = plan.changes.filter((c) => c.action === 'conflict' || c.action === 'removed').length;
        if (review) {
            const show = 'Show Problems';
            void vscode.window.showInformationMessage(`API sync: ${summary(plan)}. See Problems for the requests to review.`, show).then((c) => {
                if (c === show) {
                    void vscode.commands.executeCommand('workbench.actions.view.problems');
                }
            });
        } else {
            void vscode.window.setStatusBarMessage(`Hurl: API sync, ${summary(plan)}`, 8000);
        }
        return true;
    }

    // ---- Running the CLI and applying its plan ----

    private async plan(root: string, extra: string[], title: string, offline = false): Promise<SyncPlan | undefined> {
        const args = ['sync', '--root', root, '--dry-run', '--json', ...(offline ? ['--offline'] : []), ...extra];
        const run = () => this.exec(args, root);
        const out = offline ? await run() : await vscode.window.withProgress({ location: vscode.ProgressLocation.Notification, title: `Hurl: ${title}...` }, run);
        try {
            return parsePlan(out.stdout);
        } catch (e) {
            this.log.appendLine(`hurl-tools ${args.join(' ')}\n${out.stdout}${out.stderr}`);
            if (!offline) {
                const show = 'Show Log';
                void vscode.window.showErrorMessage(`API sync failed: ${(out.stderr.trim().split('\n').pop() || (e as Error).message)}`, show).then((c) => c && this.log.show());
            }
            return undefined;
        }
    }

    private async exec(args: string[], cwd: string): Promise<{ stdout: string; stderr: string }> {
        const t = this.tool();
        const command = t.source === 'legacy-setting' ? 'hurl-tools' : t.command;
        // The project's keychain secrets, for `{{name}}` in a source's download headers.
        const env = await runEnvironment(cwd);
        return new Promise((resolve) => {
            execFile(command, args, { cwd, env, maxBuffer: 256 * 1024 * 1024, windowsHide: true }, (err, stdout, stderr) => {
                resolve({ stdout: String(stdout ?? ''), stderr: String(stderr ?? '') + (err && !stdout ? `\n${err.message}` : '') });
            });
        });
    }

    /** Applies a plan's writes (and an optional settings.json change) as one undoable edit. */
    private async apply(root: string, plan: SyncPlan, title: string, extra?: { file: string; text: string }): Promise<boolean> {
        const preview = vscode.workspace.getConfiguration('hurl.sync').get<boolean>('previewChanges', false);
        const edit = new vscode.WorkspaceEdit();
        const touched: vscode.Uri[] = [];
        const setText = async (file: string, text: string, label: string) => {
            const uri = vscode.Uri.file(file);
            const meta: vscode.WorkspaceEditEntryMetadata = { label, needsConfirmation: false };
            if (fs.existsSync(file)) {
                const doc = await vscode.workspace.openTextDocument(uri);
                edit.replace(uri, new vscode.Range(0, 0, doc.lineCount, 0), text, meta);
            } else {
                edit.createFile(uri, { ignoreIfExists: true }, meta);
                edit.insert(uri, new vscode.Position(0, 0), text, meta);
            }
            touched.push(uri);
        };
        if (extra) {
            await setText(extra.file, extra.text, 'Settings: API description source');
        }
        for (const c of writes(plan)) {
            const file = path.join(root, ...c.path.split('/'));
            if (c.action === 'delete') {
                edit.deleteFile(vscode.Uri.file(file), { ignoreIfNotExists: true }, { label: changeLabel(c), needsConfirmation: false });
            } else {
                await setText(file, c.content ?? '', changeLabel(c));
            }
        }
        if (!edit.size) {
            return true;
        }
        if (preview) {
            // VS Code opens the Refactor Preview when any entry needs confirmation, and lists
            // those entries unticked. So the real changes don't ask, and start ticked: Apply
            // writes them all, and unticking skips one. This one entry asks, so the preview
            // opens; it deletes a file that never exists, which the preview leaves out and
            // which changes nothing if applied.
            edit.deleteFile(vscode.Uri.file(path.join(root, '.hurl', PREVIEW_MARKER)), { ignoreIfNotExists: true }, { label: 'Review', needsConfirmation: true });
        }
        const ok = await vscode.workspace.applyEdit(edit);
        if (ok) {
            const want = new Set(touched.map((u) => u.toString()));
            await Promise.all(vscode.workspace.textDocuments.filter((d) => want.has(d.uri.toString()) && d.isDirty).map((d) => d.save()));
        }
        // Report what was written, not what was planned: in the Refactor Preview the
        // person picks which changes to apply.
        const planned = writes(plan);
        const done = planned.filter((c) => {
            const file = path.join(root, ...c.path.split('/'));
            // VS Code writes new files with the platform's line endings (CRLF on Windows).
            const lf = (t: string) => t.replace(/\r\n/g, '\n');
            return c.action === 'delete' ? !fs.existsSync(file) : lf(readText(file)) === lf(c.content ?? '');
        }).length;
        if (!ok || done === 0) {
            this.log.appendLine(`${title}: nothing applied (${planned.length} change(s) offered${preview ? ', discarded or all unticked in the Refactor Preview' : ''})`);
            return false;
        }
        this.log.appendLine(`${title}: ${summary(plan)} (${done} of ${planned.length} file change(s) applied)`);
        return true;
    }

    private reportErrors(plan: SyncPlan): void {
        if (!plan.errors.length) {
            return;
        }
        plan.errors.forEach((e) => this.log.appendLine(`API sync: ${e}`));
        const show = 'Show Log';
        void vscode.window.showWarningMessage(`API sync: ${plan.errors[0]}`, show).then((c) => c && this.log.show());
    }

    /** Once after a pull: offers to store the API's auth variables ({{token}}, {{api_key}}) as secrets. */
    private async offerSecrets(root: string, names: string[]): Promise<void> {
        const env = await runEnvironment(root);
        const defined = collectVariables(root);
        const missing = names.filter((n) => !(n in defined) && env[`HURL_SECRET_${n}`] === undefined && env[`HURL_${n}`] === undefined);
        if (!missing.length) {
            return;
        }
        const set = 'Set Secrets...';
        const list = missing.map((n) => `{{${n}}}`).join(', ');
        if (await vscode.window.showInformationMessage(`This API's requests use ${list}. Store ${missing.length === 1 ? 'it' : 'them'} as secrets (kept in your keychain, never in the repo)?`, set) !== set) {
            return;
        }
        for (const n of missing) {
            await vscode.commands.executeCommand('hurl.setSecret', vscode.Uri.file(root), n);
        }
    }

    /** Offers to set the base URL variable when the project does not define it yet. */
    private async offerHost(root: string, name: string): Promise<void> {
        const server = serverFor(readText(path.join(root, '.hurl', 'schemas', 'operations.json')), name);
        if (!server || /^\/|\{/.test(server.server) || server.variable in collectVariables(root)) {
            return;
        }
        const add = 'Add to .hurl/.env';
        if (await vscode.window.showInformationMessage(`Set {{${server.variable}}} to ${server.server}?`, add) === add) {
            const env = path.join(root, '.hurl', '.env');
            await editText(env, (text) => setDotenv(text, server.variable, server.server));
        }
    }

    // ---- Picking ----

    private async pickRoot(withSources: boolean, near?: string): Promise<string | undefined> {
        if (near) {
            for (let dir = fs.statSync(near).isDirectory() ? near : path.dirname(near); ; dir = path.dirname(dir)) {
                if (fs.existsSync(path.join(dir, '.hurl'))) {
                    return dir;
                }
                if (path.dirname(dir) === dir) {
                    break;
                }
            }
        }
        let roots = await findProjects();
        if (withSources) {
            roots = roots.filter((r) => readSources(readText(settingsFile(r))).length);
            if (!roots.length) {
                roots = await findProjects();
            }
        }
        if (!roots.length) {
            const folder = vscode.workspace.workspaceFolders?.length === 1
                ? vscode.workspace.workspaceFolders[0]
                : await vscode.window.showWorkspaceFolderPick({ placeHolder: 'Folder for the generated requests' });
            return folder?.uri.fsPath;
        }
        if (roots.length === 1) {
            return roots[0];
        }
        return (await vscode.window.showQuickPick(
            roots.map((r) => ({ label: path.basename(r), description: vscode.workspace.asRelativePath(r, true), r })),
            { title: 'Which Hurl project?' }))?.r;
    }

    /** A description file in the workspace, a file elsewhere, or a URL; relative to `root` when inside it. */
    private async pickDescription(root: string, given?: string): Promise<string | undefined> {
        const rel = (file: string) => {
            const r = path.relative(root, file);
            return r && !r.startsWith('..') && !path.isAbsolute(r) ? r.split(path.sep).join('/') : file;
        };
        if (given) {
            return rel(given);
        }
        const found = (await vscode.workspace.findFiles('**/*.{json,yaml,yml}', '{**/node_modules/**,**/.hurl/**}', 400))
            .filter((u) => looksLikeSpec(head(u.fsPath)))
            .slice(0, 30);
        const url = { label: '$(link) From a URL...', id: 'url' };
        const browse = { label: '$(folder-opened) Choose a File...', id: 'file' };
        const picked = await vscode.window.showQuickPick([
            ...found.map((u) => ({ label: `$(file) ${path.basename(u.fsPath)}`, description: vscode.workspace.asRelativePath(u, true), id: u.fsPath })),
            url, browse
        ], { title: 'Pull from OpenAPI/Swagger', placeHolder: found.length ? 'API descriptions found in the workspace' : 'No OpenAPI or Swagger files found in the workspace' });
        if (!picked) {
            return undefined;
        }
        if (picked.id === 'url') {
            return vscode.window.showInputBox({
                title: 'Pull from OpenAPI/Swagger: URL',
                prompt: 'URL of an OpenAPI 3 or Swagger 2 description (JSON or YAML)',
                placeHolder: 'https://petstore3.swagger.io/api/v3/openapi.json',
                validateInput: (v) => (/^https?:\/\/\S+$/i.test(v.trim()) ? undefined : 'Enter an http(s) URL.')
            }).then((v) => v?.trim());
        }
        if (picked.id === 'file') {
            const uris = await vscode.window.showOpenDialog({ canSelectMany: false, defaultUri: vscode.Uri.file(root), filters: { 'OpenAPI / Swagger': ['json', 'yaml', 'yml'] }, openLabel: 'Pull' });
            return uris?.[0] && rel(uris[0].fsPath);
        }
        return rel(picked.id);
    }

    // ---- Background checks and Problems ----

    private onSaved(file: string): void {
        if (!enabled()) {
            return;
        }
        for (const root of this.state.keys()) {
            const inProject = file.startsWith(root + path.sep);
            const same = (a: string, b: string) => a === b || real(a) === real(b);
            const isSource = readSources(readText(settingsFile(root))).some((s) => isLocal(s) && same(path.resolve(root, s.from!), file));
            if (isSource || (inProject && (file.endsWith('.hurl') && this.byFile.has(file)))) {
                this.schedule(root);
            }
        }
    }

    private async checkAll(): Promise<void> {
        if (!enabled()) {
            this.state.clear();
            this.byFile.clear();
            this.diagnostics.clear();
            return;
        }
        for (const root of await findProjects()) {
            if (readSources(readText(settingsFile(root))).length) {
                this.schedule(root);
            }
        }
    }

    private schedule(root: string): void {
        if (!enabled()) {
            return;
        }
        clearTimeout(this.timers.get(root));
        this.timers.set(root, setTimeout(() => void this.check(root), 750));
    }

    /** Checks the project's local description files without changing anything. */
    async check(root: string): Promise<void> {
        const sources = readSources(readText(settingsFile(root)));
        const local = sources.filter(isLocal).map((s) => s.name);
        if (!local.length) {
            this.publish(root, undefined, sources.map((s) => s.name));
            return;
        }
        const plan = await this.plan(root, [], 'Checking API descriptions', true);
        if (plan) {
            this.publish(root, plan, local);
        }
    }

    /**
     * Records a plan's findings. `only` limits the update to those sources (a background
     * check of local files); undefined replaces everything (a full sync).
     */
    private publish(root: string, plan: SyncPlan | undefined, only: string[] | undefined): void {
        const configured = readSources(readText(settingsFile(root))).map((s) => s.name);
        const st = this.state.get(root) ?? { findings: new Map(), pending: new Map(), errors: new Map() };
        this.state.set(root, st);
        const names = only ?? configured;
        for (const n of names) {
            st.findings.delete(n);
            st.pending.delete(n);
            st.errors.delete(n);
        }
        // Forget sources that are no longer configured (their requests still report "removed").
        for (const n of [...st.pending.keys(), ...st.errors.keys()]) {
            if (!configured.includes(n)) {
                st.pending.delete(n);
                st.errors.delete(n);
            }
        }
        if (plan) {
            const inScope = (s: string) => !only || only.includes(s) || !configured.includes(s);
            for (const f of findings(plan).filter((x) => inScope(x.source))) {
                st.findings.set(f.source, [...(st.findings.get(f.source) ?? []), f]);
            }
            if (only) {
                for (const [s, n] of pendingBySource(plan)) {
                    if (only.includes(s)) {
                        st.pending.set(s, n);
                    }
                }
            }
            for (const e of plan.errors) {
                const s = errorSource(e);
                if (s && names.includes(s)) {
                    st.errors.set(s, e.slice(s.length + 2));
                }
            }
        }
        this.render();
    }

    private render(): void {
        this.diagnostics.clear();
        this.byFile.clear();
        const all = new Map<string, vscode.Diagnostic[]>();
        const add = (file: string, d: vscode.Diagnostic) => all.set(file, [...(all.get(file) ?? []), d]);
        for (const [root, st] of this.state) {
            for (const f of [...st.findings.values()].flat()) {
                const file = path.join(root, ...f.path.split('/'));
                if (!fs.existsSync(file)) {
                    continue;
                }
                // The request line (or the first line): a real range, which VS Code requires.
                const lines = readText(file).split(/\r?\n/);
                const at = Math.max(lines.findIndex((l) => /^[A-Z]+\s+\S/.test(l)), 0);
                const d = new vscode.Diagnostic(new vscode.Range(at, 0, at, lines[at]?.length ?? 0), f.message,
                    f.kind === 'conflict' ? vscode.DiagnosticSeverity.Warning : vscode.DiagnosticSeverity.Information);
                d.source = SOURCE;
                d.code = f.kind === 'conflict' ? 'changed-upstream' : 'removed-upstream';
                add(file, d);
                this.byFile.set(file, { root, finding: f });
            }
            const settings = settingsFile(root);
            const text = readText(settings);
            const at = (name: string) => {
                const span = sourceSpan(text, name);
                if (!span) {
                    return new vscode.Range(0, 0, 0, 0);
                }
                const pos = (o: number) => {
                    const before = text.slice(0, o).split('\n');
                    return new vscode.Position(before.length - 1, before[before.length - 1].length);
                };
                return new vscode.Range(pos(span.offset), pos(span.offset + span.length));
            };
            for (const [name, n] of st.pending) {
                const parts = [n.create && `${n.create} new`, n.update && `${n.update} changed`].filter(Boolean).join(' and ');
                const d = new vscode.Diagnostic(at(name), `"${name}" has ${parts} operation${n.create + n.update === 1 ? '' : 's'} not synced yet. Run Hurl: Sync API Schemas.`, vscode.DiagnosticSeverity.Information);
                d.source = SOURCE;
                d.code = 'not-synced';
                add(settings, d);
            }
            for (const [name, message] of st.errors) {
                const d = new vscode.Diagnostic(at(name), `"${name}" could not be read: ${message}`, vscode.DiagnosticSeverity.Warning);
                d.source = SOURCE;
                d.code = 'source-error';
                add(settings, d);
            }
        }
        for (const [file, ds] of all) {
            this.diagnostics.set(vscode.Uri.file(file), ds);
        }
    }

    /** Problems found for a file (for tests and the API). */
    problems(file: string): readonly vscode.Diagnostic[] {
        return this.diagnostics.get(vscode.Uri.file(file)) ?? [];
    }

    provideTextDocumentContent(uri: vscode.Uri): string {
        return this.byFile.get(uri.query)?.finding.upstream ?? '';
    }

    provideCodeActions(doc: vscode.TextDocument, _range: vscode.Range, context: vscode.CodeActionContext): vscode.CodeAction[] {
        const ours = context.diagnostics.filter((d) => d.source === SOURCE);
        if (!ours.length) {
            return [];
        }
        const file = doc.uri.fsPath;
        const hit = this.byFile.get(file);
        const actions: vscode.CodeAction[] = [];
        const action = (title: string, d: vscode.Diagnostic, preferred = false) => {
            const a = new vscode.CodeAction(title, vscode.CodeActionKind.QuickFix);
            a.diagnostics = [d];
            a.isPreferred = preferred;
            actions.push(a);
            return a;
        };
        for (const d of ours) {
            if (d.code === 'changed-upstream' && hit?.finding.upstream !== undefined) {
                const upstream = action('Take Upstream Version', d);
                upstream.edit = new vscode.WorkspaceEdit();
                upstream.edit.replace(doc.uri, new vscode.Range(0, 0, doc.lineCount, 0), hit.finding.upstream);
                action('Keep My Version', d).command = { command: 'hurl.sync.run', title: 'Keep My Version', arguments: [{ root: hit.root, accept: [hit.finding.path] }] };
                action('Compare with Upstream', d, true).command = {
                    command: 'vscode.diff', title: 'Compare',
                    arguments: [vscode.Uri.from({ scheme: UPSTREAM, path: `/${path.basename(file)}`, query: file }), doc.uri, `${path.basename(file)} (upstream ↔ yours)`]
                };
            } else if (d.code === 'removed-upstream' && hit) {
                const del = action('Delete This Request', d);
                del.edit = new vscode.WorkspaceEdit();
                del.edit.deleteFile(doc.uri, { ignoreIfNotExists: true });
            } else if (d.code === 'not-synced' || d.code === 'source-error') {
                const root = path.dirname(path.dirname(file));
                action('Sync API Schemas Now', d, d.code === 'not-synced').command = { command: 'hurl.sync.run', title: 'Sync', arguments: [{ root }] };
            }
        }
        return actions;
    }
}

function head(file: string): string {
    try {
        const fd = fs.openSync(file, 'r');
        const buf = Buffer.alloc(4096);
        const n = fs.readSync(fd, buf, 0, buf.length, 0);
        fs.closeSync(fd);
        return buf.subarray(0, n).toString('utf8');
    } catch {
        return '';
    }
}
