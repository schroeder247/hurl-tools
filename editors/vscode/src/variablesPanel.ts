import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { inheritedLevels, readSettings } from './project';
import { requireSecret } from './projectEdit';
import type { ProfilePicker } from './profiles';
import { webviewAssets, webviewOptions } from './response';
import { projectRoot } from './run';
import type { ProjectSecrets } from './secrets';
import { findProjects, findVariableUses, readText, writeText } from './sidebar';
import {
    buildVariables, hasValue, jsonBroken, nameProblem, Place, placeAt, removeValue, renameValue, SecretInfo, setValue,
    VariablesInfo, VariablesState
} from './variablesModel';
import { renderVariablesHtml, VariablesMessage } from './variablesView';

/** Asks the language server which sources each variable of a project has. */
export type VariablesSource = (root: string) => Promise<VariablesInfo | undefined>;

export interface VariablesPanelDeps {
    source: VariablesSource;
    secrets: ProjectSecrets;
    profiles: ProfilePicker;
    /** Fires after each run, which can write captured values. */
    onDidRun: vscode.Event<unknown>;
}

interface Change {
    file: string;
    /** Undefined when the change created the file. */
    before?: string;
    after: string;
    text: string;
}

/**
 * The variable editor: one tab that lists every variable a project sees and saves each
 * change where that value is stored: a `.env` line, a value in settings.json or in a
 * profile, or the OS keychain. The files stay the source of truth, so the page is drawn
 * again whenever one changes.
 */
export class VariablesPanel implements vscode.Disposable {
    static readonly viewType = 'hurl.variablesEditor';
    private static current: VariablesPanel | undefined;
    private readonly subs: vscode.Disposable[] = [];
    private built: ReturnType<typeof buildVariables> | undefined;
    private broken: string[] = [];
    /** File changes made here, newest last, which Undo takes back one by one. */
    private changes: Change[] = [];
    private timer: NodeJS.Timeout | undefined;
    private queue: Promise<unknown> = Promise.resolve();
    private stateNow: VariablesState | undefined;
    /** Counts reads of the state, to keep an older one from replacing a newer. */
    private loads = 0;
    private newest = 0;
    private disposed = false;

    private constructor(private readonly panel: vscode.WebviewPanel, private root: string, private readonly deps: VariablesPanelDeps) {
        panel.webview.html = renderVariablesHtml(webviewAssets(panel.webview), undefined);
        panel.onDidDispose(() => this.dispose(), null, this.subs);
        panel.webview.onDidReceiveMessage((m: VariablesMessage) => void this.handle(m), null, this.subs);
        const watcher = vscode.workspace.createFileSystemWatcher('**/.hurl/{settings.json,.env*}');
        const later = () => this.refreshSoon();
        this.subs.push(
            watcher, watcher.onDidChange(later), watcher.onDidCreate(later), watcher.onDidDelete(later),
            deps.secrets.onDidChange(later), deps.profiles.onDidChange(later), deps.onDidRun(later),
            vscode.workspace.onDidSaveTextDocument((d) => {
                if (d.languageId === 'hurl' || d.uri.fsPath.includes(`${path.sep}.hurl${path.sep}`)) {
                    later();
                }
            }),
            // Levels above the workspace folder have no watcher: read them when the tab is shown.
            panel.onDidChangeViewState((e) => e.webviewPanel.visible && later())
        );
    }

    static get active(): VariablesPanel | undefined {
        return VariablesPanel.current;
    }

    /** Opens the editor for the project at `root`, or moves the open one there. */
    static async show(root: string, deps: VariablesPanelDeps): Promise<VariablesPanel> {
        let p = VariablesPanel.current;
        if (p) {
            p.root = root;
            p.panel.reveal();
        } else {
            const panel = vscode.window.createWebviewPanel(VariablesPanel.viewType, 'Hurl Variables', vscode.ViewColumn.Active, webviewOptions());
            panel.iconPath = new vscode.ThemeIcon('symbol-variable');
            p = VariablesPanel.current = new VariablesPanel(panel, root, deps);
        }
        await p.refresh();
        return p;
    }

    /** What the page shows now (for tests). */
    state(): VariablesState | undefined {
        return this.stateNow;
    }

    private refreshSoon(): void {
        clearTimeout(this.timer);
        this.timer = setTimeout(() => void this.refresh(), 150);
    }

    async refresh(): Promise<void> {
        const root = this.root;
        const state = await this.load();
        // Another project was picked, or the tab closed, while this one was read.
        if (!this.disposed && root === this.root) {
            await this.panel.webview.postMessage({ type: 'state', state });
        }
    }

    private async load(): Promise<VariablesState> {
        const root = this.root;
        const load = ++this.loads;
        const { source, secrets, profiles } = this.deps;
        const [info, projects] = await Promise.all([source(root).catch(() => undefined), findProjects()]);
        const levels = [root, ...inheritedLevels(root).reverse()];
        const settings = readSettings(root);
        const owners = new Map<string, string>();
        for (const level of levels) {
            for (const name of Object.keys(await secrets.own(level))) {
                owners.set(name, owners.get(name) ?? level);
            }
        }
        const secretInfo: SecretInfo[] = [...new Set([...settings.requiredSecrets, ...owners.keys()])].map((name) => ({ name, owner: owners.get(name) }));
        const broken = levels.map((l) => path.join(l, '.hurl', 'settings.json')).filter((f) => jsonBroken(readText(f)));
        const built = buildVariables({
            info: info ?? { root, levels, variables: [] },
            projects: projects.includes(root) ? projects : [root, ...projects],
            profile: profiles.forRoot(root), profiles: settings.profiles,
            secrets: secretInfo, broken, read: readText, lastChange: this.changes[this.changes.length - 1]?.text
        });
        const state = info ? built.state : { ...built.state, offline: true };
        if (root === this.root) {
            // A read that began before an edit can end after the one that followed the edit.
            if (load < this.newest && this.stateNow) {
                return this.stateNow;
            }
            this.newest = load;
            this.built = built;
            this.broken = broken;
            this.stateNow = state;
        }
        return state;
    }

    /** Runs one message of the page; changes run one at a time, each on the text the last one left. */
    handle(m: VariablesMessage): Promise<void> {
        const next = this.queue.then(() => this.run(m)).catch((err: unknown) => {
            const message = err instanceof Error ? err.message : String(err);
            if (m.type === 'set' || m.type === 'add') {
                void this.panel.webview.postMessage({ type: 'error', id: m.type === 'set' ? m.id : undefined, message });
            } else {
                void vscode.window.showErrorMessage(message);
            }
        });
        this.queue = next;
        return next;
    }

    private find(id: string): { place?: Place; name: string } {
        const place = this.built?.places.get(id);
        return { place, name: id.split('\u0000')[0] };
    }

    private async run(m: VariablesMessage): Promise<void> {
        switch (m.type) {
            case 'set': {
                const { place, name } = this.find(m.id);
                if (!place) {
                    throw new Error('This value moved or was deleted. Refresh and try again.');
                }
                await this.store(place, name, m.value, false);
                await this.panel.webview.postMessage({ type: 'saved', id: m.id, value: m.value, state: await this.load() });
                return;
            }
            case 'add': {
                const problem = nameProblem(m.name);
                const target = this.built?.targets.get(m.target);
                if (problem || !target) {
                    throw new Error(problem ?? 'Pick where to save it.');
                }
                await this.store(placeAt(target, m.name), m.name, m.value, true);
                await this.panel.webview.postMessage({ type: 'added', state: await this.load() });
                return;
            }
            case 'delete': {
                const { place, name } = this.find(m.id);
                if (place?.kind === 'keychain') {
                    await this.deleteSecret(place.root, name);
                } else if (place) {
                    await this.change(place.file, (t) => removeValue(t, place, name), `Deleted ${name} from ${this.shown(place)}.`);
                }
                return this.refresh();
            }
            case 'rename': {
                const { place, name } = this.find(m.id);
                if (!place || place.kind === 'keychain') {
                    return;
                }
                const to = await vscode.window.showInputBox({ title: `Rename ${name}`, value: name, prompt: `In ${this.shown(place)}. Used as {{name}} in .hurl files.`, validateInput: nameProblem });
                if (to && to !== name) {
                    await this.change(place.file, (t) => renameValue(t, place, name, to), `Renamed ${name} to ${to} in ${this.shown(place)}.`);
                    await this.refresh();
                    void findVariableUses(this.root, name, to);
                }
                return;
            }
            case 'open': {
                const at = this.built?.opens.get(m.id);
                if (at) {
                    await this.open(at.file, at.line);
                }
                return;
            }
            case 'openBroken':
                if (this.broken[m.index]) {
                    await this.open(this.broken[m.index], 0);
                }
                return;
            case 'copy': {
                const { name } = this.find(m.id);
                await vscode.env.clipboard.writeText(`{{${name}}}`);
                vscode.window.setStatusBarMessage(`Copied {{${name}}}`, 2000);
                return;
            }
            case 'project':
                if ((await findProjects()).includes(m.root)) {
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
            case 'restart':
                await vscode.commands.executeCommand('hurl.restartLsp');
                return this.refresh();
        }
    }

    private shown(place: Place): string {
        if (place.kind === 'keychain') {
            return 'the keychain';
        }
        const file = path.relative(path.dirname(this.root), place.file).replace(/\\/g, '/');
        const base = file.startsWith('../') ? path.basename(path.dirname(path.dirname(place.file))) + '/.hurl/' + path.basename(place.file) : file;
        return place.kind === 'json' && place.path[0] === 'profiles' ? `${base} (profile ${place.path[1]})` : base;
    }

    private async store(place: Place, name: string, value: string, add: boolean): Promise<void> {
        if (place.kind === 'keychain') {
            if (!value) {
                throw new Error('Type the secret\'s value.');
            }
            if (add && name in (await this.deps.secrets.own(place.root))) {
                throw new Error(`${name} is already in the keychain. Change it in the list below.`);
            }
            await this.deps.secrets.store(place.root, name, value);
            // Teammates get asked for it too: record the name (never the value) in settings.json.
            const settings = path.join(place.root, '.hurl', 'settings.json');
            if (!readSettings(place.root).requiredSecrets.includes(name) && !jsonBroken(readText(settings))) {
                await writeText(settings, requireSecret(readText(settings), name));
            }
            // An earlier file change is no longer the last one, so Undo would surprise.
            this.changes = [];
            return;
        }
        await this.change(place.file, (text) => {
            if (add && hasValue(text, place, name)) {
                throw new Error(`${name} is already set in ${this.shown(place)}. Change it in the list below.`);
            }
            return setValue(text, place, name, value);
        }, `Saved ${name} to ${this.shown(place)}.`);
    }

    /** Edits one file and remembers it for Undo. An unsaved file is left alone. */
    private async change(file: string, edit: (text: string) => string, text: string): Promise<void> {
        const open = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === vscode.Uri.file(file).fsPath);
        if (open?.isDirty) {
            throw new Error(`${path.basename(file)} has unsaved changes in an editor. Save or revert it first.`);
        }
        const before = fs.existsSync(file) ? await fs.promises.readFile(file, 'utf8') : undefined;
        const after = edit(before ?? '');
        if (after !== before) {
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
            throw new Error(`${path.basename(last.file)} changed since, so this can't be undone here.`);
        }
        if (last.before === undefined) {
            await fs.promises.rm(last.file, { force: true });
        } else {
            await writeText(last.file, last.before);
        }
    }

    private async deleteSecret(root: string, name: string): Promise<void> {
        const required = readSettings(root).requiredSecrets.includes(name);
        const ok = await vscode.window.showWarningMessage(`Delete secret ${name} from your keychain?`,
            { modal: true, detail: required ? 'settings.json still lists it as required, so it stays in the list as not set.' : undefined }, 'Delete');
        if (ok === 'Delete') {
            await this.deps.secrets.removeName(root, name);
        }
    }

    private async open(file: string, line: number): Promise<void> {
        const pos = new vscode.Position(line, 0);
        await vscode.window.showTextDocument(vscode.Uri.file(file), { viewColumn: vscode.ViewColumn.Beside, selection: new vscode.Range(pos, pos) });
    }

    dispose(): void {
        if (this.disposed) {
            return;
        }
        this.disposed = true;
        if (VariablesPanel.current === this) {
            VariablesPanel.current = undefined;
        }
        clearTimeout(this.timer);
        this.subs.forEach((d) => d.dispose());
        this.panel.dispose();
    }
}

/** The project a command's argument names: a tree node, a file, the active file's, or the only one. */
async function rootFrom(arg: unknown): Promise<string | undefined> {
    if (arg instanceof vscode.Uri) {
        return projectRoot(arg.fsPath);
    }
    const node = arg as { root?: unknown; layer?: { root?: unknown }; under?: unknown } | undefined;
    const root = node?.root ?? node?.under ?? node?.layer?.root;
    if (typeof root === 'string') {
        return root;
    }
    const file = vscode.window.activeTextEditor?.document.uri;
    if (file?.scheme === 'file' && fs.existsSync(path.join(projectRoot(file.fsPath), '.hurl'))) {
        return projectRoot(file.fsPath);
    }
    // The page has a project picker, so several projects need no question first.
    return VariablesPanel.active?.state()?.root ?? (await findProjects())[0];
}

export function registerVariablesPanel(context: vscode.ExtensionContext, deps: VariablesPanelDeps): void {
    context.subscriptions.push(
        vscode.commands.registerCommand('hurl.vars.openEditor', async (arg?: unknown) => {
            const root = await rootFrom(arg);
            if (!root) {
                void vscode.window.showInformationMessage('Create a Hurl project first.', 'Create Hurl Project').then((pick) => pick && vscode.commands.executeCommand('hurl.initProject'));
                return;
            }
            await VariablesPanel.show(root, deps);
        }),
        { dispose: () => VariablesPanel.active?.dispose() }
    );
}
