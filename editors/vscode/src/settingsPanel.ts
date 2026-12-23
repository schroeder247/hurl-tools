import { execFile } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { inheritedLevels } from './project';
import type { ProfilePicker } from './profiles';
import { webviewAssets, webviewOptions } from './response';
import { projectRoot } from './run';
import type { ToolCommand } from './server';
import { dropSetting, pathIn, placeId, putSetting, SettingsLayer, SettingsReport, SettingsState, valueProblem } from './settingsModel';
import { renderSettingsHtml, SettingsMessage } from './settingsView';
import { findProjects, readText, writeText } from './sidebar';

export interface SettingsPanelDeps {
    tool: () => ToolCommand;
    profiles: ProfilePicker;
}

interface Change {
    file: string;
    /** Undefined when the change created the file. */
    before?: string;
    after: string;
    text: string;
}

/**
 * The settings page: one tab with every setting of the project's `.hurl/settings.json`, of the
 * levels above it and of its profiles. `hurl-tools settings` says what there is and which value
 * runs use, so the page can't disagree with a run; changes go to the files, which stay the
 * source of truth.
 */
export class SettingsPanel implements vscode.Disposable {
    static readonly viewType = 'hurl.settingsEditor';
    private static current: SettingsPanel | undefined;
    private readonly subs: vscode.Disposable[] = [];
    /** File changes made here, newest last, which Undo takes back one by one. */
    private changes: Change[] = [];
    private timer: NodeJS.Timeout | undefined;
    private queue: Promise<unknown> = Promise.resolve();
    private stateNow: SettingsState | undefined;
    /** Loads started so far, and the one that is shown: a slow one never replaces a newer one. */
    private loads = 0;
    private shownLoad = 0;
    private disposed = false;

    private constructor(private readonly panel: vscode.WebviewPanel, private root: string, private readonly deps: SettingsPanelDeps) {
        panel.webview.html = renderSettingsHtml(webviewAssets(panel.webview), undefined);
        panel.onDidDispose(() => this.dispose(), null, this.subs);
        panel.webview.onDidReceiveMessage((m: SettingsMessage) => void this.handle(m), null, this.subs);
        const watcher = vscode.workspace.createFileSystemWatcher('**/.hurl/settings.json');
        const later = () => this.refreshSoon();
        this.subs.push(
            watcher, watcher.onDidChange(later), watcher.onDidCreate(later), watcher.onDidDelete(later),
            deps.profiles.onDidChange(later),
            vscode.workspace.onDidGrantWorkspaceTrust(later),
            // Levels above the workspace folder have no watcher: read them when the tab is shown.
            panel.onDidChangeViewState((e) => e.webviewPanel.visible && later())
        );
    }

    static get active(): SettingsPanel | undefined {
        return SettingsPanel.current;
    }

    /** Opens the page for the project at `root`, or moves the open one there. */
    static async show(root: string, deps: SettingsPanelDeps, key?: string): Promise<SettingsPanel> {
        let p = SettingsPanel.current;
        if (p) {
            if (p.root !== root) {
                p.root = root;
                p.changes = [];
            }
            p.panel.reveal();
        } else {
            const options = { ...webviewOptions(), enableFindWidget: true };
            const panel = vscode.window.createWebviewPanel(SettingsPanel.viewType, 'Hurl Settings', vscode.ViewColumn.Active, options);
            panel.iconPath = new vscode.ThemeIcon('settings-gear');
            p = SettingsPanel.current = new SettingsPanel(panel, root, deps);
        }
        await p.refresh();
        if (key) {
            await p.panel.webview.postMessage({ type: 'reveal', key });
        }
        return p;
    }

    /** What the page shows now (for tests). */
    state(): SettingsState | undefined {
        return this.stateNow;
    }

    private refreshSoon(): void {
        clearTimeout(this.timer);
        this.timer = setTimeout(() => void this.refresh(), 150);
    }

    async refresh(): Promise<void> {
        const root = this.root;
        try {
            const state = await this.load();
            // Another project was picked, a change was saved, or the tab closed, meanwhile.
            if (!this.disposed && root === this.root && state === this.stateNow) {
                await this.panel.webview.postMessage({ type: 'state', state });
            }
        } catch (err) {
            if (!this.disposed && root === this.root) {
                await this.panel.webview.postMessage({ type: 'problem', message: err instanceof Error ? err.message : String(err), untrusted: !vscode.workspace.isTrusted });
            }
        }
    }

    private report(root: string, profile: string | undefined): Promise<SettingsReport> {
        if (!vscode.workspace.isTrusted) {
            throw new Error('Trust this folder to see its settings here: Restricted Mode doesn\'t run hurl-tools. settings.json itself can be edited.');
        }
        const t = this.deps.tool();
        const legacy = t.source === 'legacy-setting';
        const args = [...(legacy ? [] : t.args.slice(0, -1)), 'settings', '--json', '--root', root, ...(profile ? ['--profile', profile] : [])];
        return new Promise((resolve, reject) => {
            execFile(legacy ? 'hurl-tools' : t.command, args, { cwd: root, maxBuffer: 16 * 1024 * 1024, windowsHide: true }, (err, stdout, stderr) => {
                if (err) {
                    reject(new Error(String(stderr || err.message).replace(/^error:\s*/i, '').trim().split('\n')[0]));
                    return;
                }
                try {
                    resolve(JSON.parse(stdout) as SettingsReport);
                } catch (e) {
                    reject(e as Error);
                }
            });
        });
    }

    private async load(): Promise<SettingsState> {
        const root = this.root;
        const nth = ++this.loads;
        const picked = this.deps.profiles.forRoot(root);
        const [report, projects] = await Promise.all([this.report(root, picked), findProjects()]);
        const all = projects.includes(root) ? projects : [root, ...projects];
        // Upper levels have settings of their own to edit too.
        const roots = [...new Set([...all, ...inheritedLevels(root)])].sort();
        const state: SettingsState = {
            ...report,
            root,
            projects: roots.map((r) => ({ root: r, label: vscode.workspace.asRelativePath(r, true) === r ? path.basename(r) : vscode.workspace.asRelativePath(r, true) })),
            places: report.layers.map((l) => ({ id: placeId(l), label: this.label(l, report), file: this.shown(l.file) })),
            tabs: report.layers.map((_, i) => i).sort((a, b) => {
                const [x, y] = [report.layers[a], report.layers[b]];
                return (x.profile ?? '').localeCompare(y.profile ?? '') || x.level - y.level;
            }),
            broken: report.broken.map((f) => this.shown(f)),
            lastChange: this.changes[this.changes.length - 1]?.text
        };
        if (root === this.root && nth > this.shownLoad) {
            this.shownLoad = nth;
            this.stateNow = state;
        }
        return state;
    }

    private label(l: SettingsLayer, report: SettingsReport): string {
        const dir = path.basename(l.dir);
        if (l.profile !== undefined) {
            return `Profile ${l.profile}${l.level ? ` in ${dir}` : ''}`;
        }
        return l.level === 0 ? (report.layers.some((x) => x.level > 0) ? `This project (${dir})` : 'This project') : `${dir} (workspace)`;
    }

    private shown(file: string): string {
        const rel = path.relative(path.dirname(this.root), file).replace(/\\/g, '/');
        return rel.startsWith('../') ? `${path.basename(path.dirname(path.dirname(file)))}/.hurl/${path.basename(file)}` : rel;
    }

    /** Runs one message of the page; changes run one at a time, each on the text the last one left. */
    handle(m: SettingsMessage): Promise<void> {
        const next = this.queue.then(() => this.run(m)).catch((err: unknown) => {
            const message = err instanceof Error ? err.message : String(err);
            if (m.type === 'set' || m.type === 'reset') {
                void this.panel.webview.postMessage({ type: 'error', key: m.key, message });
            } else {
                void vscode.window.showErrorMessage(message);
            }
        });
        this.queue = next;
        return next;
    }

    private layer(place: string): SettingsLayer {
        const l = this.stateNow?.layers.find((x) => placeId(x) === place);
        if (!l) {
            throw new Error('This place is gone. Pick another one at the top.');
        }
        return l;
    }

    private async run(m: SettingsMessage): Promise<void> {
        switch (m.type) {
            case 'set':
            case 'reset': {
                const layer = this.layer(m.place);
                const setting = this.stateNow?.settings.find((s) => s.key === m.key);
                const at = setting && pathIn(setting, layer);
                if (!setting || !at) {
                    throw new Error('A profile can\'t hold this setting.');
                }
                const where = this.shown(layer.file) + (layer.profile === undefined ? '' : `, profile ${layer.profile}`);
                if (m.type === 'reset') {
                    await this.change(layer.file, (t) => dropSetting(t, at), `Reset ${m.key} in ${where}.`);
                    return this.refresh();
                }
                const problem = valueProblem(setting, m.value);
                if (problem) {
                    throw new Error(problem);
                }
                await this.change(layer.file, (t) => putSetting(t, at, m.value), `Saved ${m.key} to ${where}.`);
                await this.panel.webview.postMessage({ type: 'saved', key: m.key, value: m.value, state: await this.load() });
                return;
            }
            case 'open': {
                const layer = this.layer(m.place);
                const index = this.stateNow!.layers.indexOf(layer);
                const entry = m.key && this.stateNow!.settings.find((s) => s.key === m.key)?.set.find((e) => e.layer === index);
                return this.open(layer.file, entry ? entry.line : 0);
            }
            case 'openBroken': {
                const broken = this.stateNow?.broken[m.index];
                const layer = this.stateNow?.layers.find((l) => this.shown(l.file) === broken);
                return layer && this.open(layer.file, 0);
            }
            case 'project':
                if (this.stateNow?.projects.some((p) => p.root === m.root)) {
                    this.root = m.root;
                    this.changes = [];
                    await this.refresh();
                }
                return;
            case 'profile':
                await this.deps.profiles.setForRoot(this.root, m.name || undefined);
                return this.refresh();
            case 'undo':
                try {
                    await this.undo();
                } finally {
                    await this.refresh();
                }
                return;
            case 'trust':
                return void vscode.commands.executeCommand('workbench.trust.manage');
            case 'settingsFile':
                return void vscode.commands.executeCommand('vscode.open', vscode.Uri.file(path.join(this.root, '.hurl', 'settings.json')));
            case 'retry':
                return this.refresh();
            case 'secret':
                return void vscode.commands.executeCommand('hurl.setSecret', vscode.Uri.file(path.join(this.root, '.hurl', 'settings.json')), m.name);
            case 'editorSettings':
                return void vscode.commands.executeCommand('workbench.action.openSettings', '@ext:schroeder247.hurl');
            case 'variables':
                return void vscode.commands.executeCommand('hurl.vars.openEditor', { root: this.root });
            // These ask questions of their own, so they must not hold up the page's next change.
            case 'addProfile':
                return void vscode.commands.executeCommand('hurl.profile.add', { root: this.root });
            case 'sync':
                return void vscode.commands.executeCommand('hurl.sync.pull', vscode.Uri.file(this.root));
            case 'auth':
                return void vscode.commands.executeCommand('hurl.auth.configure', this.root);
        }
    }

    /** Edits one file and remembers it for Undo. An unsaved file is left alone. */
    private async change(file: string, edit: (text: string) => string, text: string): Promise<void> {
        const same = vscode.Uri.file(file).fsPath;
        if (vscode.workspace.textDocuments.some((d) => d.isDirty && d.uri.fsPath === same)) {
            throw new Error('settings.json has unsaved changes in an editor. Save or revert it first.');
        }
        const before = fs.existsSync(file) ? await fs.promises.readFile(file, 'utf8') : undefined;
        const after = edit(before ?? '');
        if (after !== (before ?? '')) {
            await writeText(file, after);
            this.changes.push({ file, before, after, text });
        }
    }

    private async undo(): Promise<void> {
        const last = this.changes.pop();
        if (!last) {
            return;
        }
        if (readText(last.file) !== last.after) {
            this.changes = [];
            throw new Error('settings.json changed since, so this can\'t be undone here.');
        }
        if (last.before === undefined) {
            await fs.promises.rm(last.file, { force: true });
        } else {
            await writeText(last.file, last.before);
        }
    }

    private async open(file: string, line: number): Promise<void> {
        if (!fs.existsSync(file)) {
            throw new Error(`${this.shown(file)} doesn't exist yet. Changing a setting creates it.`);
        }
        const pos = new vscode.Position(line, 0);
        const editor = await vscode.window.showTextDocument(vscode.Uri.file(file), { viewColumn: vscode.ViewColumn.Beside });
        // Right after a change on disk, VS Code can still show the text from before it, where
        // the line is another one or doesn't exist.
        if (!editor.document.isDirty && editor.document.getText() !== readText(file)) {
            await vscode.commands.executeCommand('workbench.action.files.revert');
        }
        editor.selection = new vscode.Selection(pos, pos);
        editor.revealRange(editor.selection, vscode.TextEditorRevealType.InCenterIfOutsideViewport);
    }

    dispose(): void {
        if (this.disposed) {
            return;
        }
        this.disposed = true;
        if (SettingsPanel.current === this) {
            SettingsPanel.current = undefined;
        }
        clearTimeout(this.timer);
        this.subs.forEach((d) => d.dispose());
        this.panel.dispose();
    }
}

/** The project a command's argument names: a file, a tree node, the active file's, or the only one. */
async function rootFrom(arg: unknown): Promise<string | undefined> {
    const node = arg as { root?: unknown; layer?: { root?: unknown }; under?: unknown } | undefined;
    const root = node?.root ?? node?.under ?? node?.layer?.root;
    if (typeof root === 'string') {
        return root;
    }
    const file = arg instanceof vscode.Uri ? arg : vscode.window.activeTextEditor?.document.uri;
    if (file?.scheme === 'file' && fs.existsSync(path.join(projectRoot(file.fsPath), '.hurl'))) {
        return projectRoot(file.fsPath);
    }
    // The page has a project picker, so several projects need no question first.
    return SettingsPanel.active?.state()?.root ?? (await findProjects())[0];
}

export function registerSettingsPanel(context: vscode.ExtensionContext, deps: SettingsPanelDeps): void {
    context.subscriptions.push(
        // `arg`: a file or `{ root }`; `key`: a setting such as `http.location`, or a section.
        vscode.commands.registerCommand('hurl.openSettings', async (arg?: unknown, key?: unknown) => {
            const root = await rootFrom(arg);
            if (!root) {
                void vscode.window.showInformationMessage('Create a Hurl project first.', 'Create Hurl Project').then((pick) => pick && vscode.commands.executeCommand('hurl.initProject'));
                return;
            }
            const wanted = key ?? (arg as { key?: unknown } | undefined)?.key;
            await SettingsPanel.show(root, deps, typeof wanted === 'string' ? wanted : undefined);
        }),
        { dispose: () => SettingsPanel.active?.dispose() }
    );
}
