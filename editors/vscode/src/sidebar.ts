import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { findHurlFiles, onFoldersChange } from './discovery';
import { parseJson } from './json';
import { parseEntries } from './model';
import { capturesOf, profileFiles, hookTemplate, scriptPhase, isValidSecretName, parseDotenv, inheritedLevels, readSettings } from './project';
import {
    addProfile, attachHook, removeDotenv, removeProfile, removeSettingsVariable, renameDotenv, renameProfile,
    renameSettingsVariable, requireSecret, setDotenv, unrequireSecret, setSettingsVariable, settingsVariables, typedValue, readSettingsJson
} from './projectEdit';
import { AuthManager } from './auth';
import { describeAuth } from './authModel';
import { nameProblem } from './variablesModel';
import { ProfilePicker } from './profiles';
import { hurlColumn, ResponsePanel } from './response';
import { openResponseInEditor, ResponseDocs, responseDocs } from './responseDocs';
import { runForDiff } from './responseText';
import { readRecordedRun, runLogPath, runTracePath } from './recordedRuns';
import { runLogOf } from './runLog';
import { CacheEntry, entryFailed, fromCache, HurlEntryResult, projectRoot, ResultStore, RunResult } from './run';
import { requestLineNow, runOutcome, sameRequest } from './runResults';

export { CacheEntry, fromCache };
import { ProjectSecrets } from './secrets';

/** Every Hurl project (folder with a `.hurl/` directory) in the workspace. */
export async function findProjects(): Promise<string[]> {
    const roots = new Set<string>();
    for (const u of await vscode.workspace.findFiles('**/.hurl/**', '**/node_modules/**', 2000)) {
        const parts = u.fsPath.split(path.sep);
        // The first one in the workspace: .hurl/history/ has a .hurl/ of its own once a file
        // in .hurl/ (a scratch request, a generated one) has run.
        const above = vscode.workspace.getWorkspaceFolder(u)?.uri.fsPath.split(path.sep).length ?? 0;
        const i = parts.indexOf('.hurl', above);
        if (i > 0) {
            roots.add(parts.slice(0, i).join(path.sep) || path.sep);
        }
    }
    for (const u of await findHurlFiles()) {
        const root = projectRoot(u.fsPath);
        if (fs.existsSync(path.join(root, '.hurl'))) {
            roots.add(root);
        }
    }
    return [...roots].sort();
}

/**
 * The project a title-bar or palette command acts on: the active file's project, the only
 * project, or the one the person picks when the workspace has several.
 */
export async function targetProject(title = 'Which Hurl project?'): Promise<string | undefined> {
    const doc = vscode.window.activeTextEditor?.document;
    if (doc?.uri.scheme === 'file') {
        const root = projectRoot(doc.uri.fsPath);
        if (fs.existsSync(path.join(root, '.hurl'))) {
            return root;
        }
    }
    const roots = await findProjects();
    if (roots.length <= 1) {
        return roots[0];
    }
    const pick = await vscode.window.showQuickPick(
        roots.map((r) => ({ label: path.basename(r), description: vscode.workspace.asRelativePath(r, true), root: r })),
        { title, placeHolder: 'Pick a project (a folder with .hurl/)' }
    );
    return pick?.root;
}

export function projectItem(root: string): vscode.TreeItem {
    const item = new vscode.TreeItem(path.basename(root), vscode.TreeItemCollapsibleState.Expanded);
    item.description = vscode.workspace.asRelativePath(root, true);
    item.iconPath = new vscode.ThemeIcon('folder-library');
    item.contextValue = 'hurlProject';
    return item;
}

export function readText(file: string): string {
    try {
        return fs.readFileSync(file, 'utf8');
    } catch {
        return '';
    }
}

/** Whether an editor tab shows this file, on its own or in a diff. */
function inTab(uri: vscode.Uri): boolean {
    const same = (u: vscode.Uri) => u.toString() === uri.toString();
    return vscode.window.tabGroups.all.some((g) => g.tabs.some(({ input }) =>
        ((input instanceof vscode.TabInputText || input instanceof vscode.TabInputCustom || input instanceof vscode.TabInputNotebook) && same(input.uri)) ||
        (input instanceof vscode.TabInputTextDiff && (same(input.original) || same(input.modified)))));
}

/** Writes through VS Code, so open editors update and the change can be undone there. */
export async function writeText(file: string, text: string): Promise<void> {
    await fs.promises.mkdir(path.dirname(file), { recursive: true });
    const uri = vscode.Uri.file(file);
    // A document stays listed for a moment after its editor closes. An edit then leaves it
    // unsaved with no editor, and its save never returns, so write past it: VS Code reads a
    // clean document again when its file changes.
    const open = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === uri.fsPath && (d.isDirty || inTab(d.uri)));
    if (!open) {
        await vscode.workspace.fs.writeFile(uri, Buffer.from(text, 'utf8'));
        return;
    }
    await caughtUp(open);
    const edit = new vscode.WorkspaceEdit();
    edit.replace(uri, new vscode.Range(0, 0, open.lineCount, 0), text);
    if (!(await vscode.workspace.applyEdit(edit)) || !(await open.save())) {
        throw new Error(`${path.basename(file)} could not be saved. The change is still in its editor.`);
    }
}

/**
 * Waits until an open editor shows what is on disk. VS Code refuses to save over a file that
 * another program has just written until its own copy has been read again.
 */
async function caughtUp(doc: vscode.TextDocument): Promise<void> {
    const lines = (t: string) => t.replace(/^\uFEFF/, '').replace(/\r\n/g, '\n');
    for (let i = 0; i < 40 && !doc.isDirty && lines(doc.getText()) !== lines(readText(doc.uri.fsPath)); i++) {
        await new Promise((done) => setTimeout(done, 50));
    }
}

/** A file's text with the unsaved edits of an open editor. */
function currentText(file: string): string {
    const same = vscode.Uri.file(file).fsPath;
    return vscode.workspace.textDocuments.find((d) => d.uri.fsPath === same)?.getText() ?? readText(file);
}

/** The profiles in a project's own settings.json, without those of the levels above. */
function ownProfiles(root: string): string[] {
    return Object.keys(readSettingsJson(readText(settingsFile(root))).profiles ?? {});
}

/**
 * Changes one of a project's files with `change`, which throws when it can't. A file with
 * unsaved edits in an editor is left alone: the change is made to the saved text.
 */
export async function editText(file: string, change: (text: string) => string): Promise<void> {
    const same = vscode.Uri.file(file).fsPath;
    if (vscode.workspace.textDocuments.some((d) => d.isDirty && d.uri.fsPath === same)) {
        throw new Error(`${path.basename(file)} has unsaved changes in an editor. Save or revert it first.`);
    }
    const before = readText(file);
    const after = change(before);
    if (after !== before) {
        await writeText(file, after);
    }
}

/** Asks for a name. `taken` ones are refused with `why`: they would replace what has them. */
const askName = (title: string, value = '', taken: string[] = [], why = 'already set', prompt: string | undefined = 'Used as {{name}} in .hurl files') =>
    vscode.window.showInputBox({ title, value, prompt, validateInput: (v) => nameProblem(v) ?? (v !== value && taken.includes(v) ? `${v} is ${why}` : undefined) });

/** After a rename, says that requests may still use the old name and offers to find them. */
export async function findVariableUses(root: string, from: string, to: string): Promise<void> {
    const pick = await vscode.window.showInformationMessage(`Renamed ${from} to ${to}. Requests still using {{${from}}} need updating.`, 'Find Uses');
    if (pick) {
        const uses = await vscode.workspace.findFiles(new vscode.RelativePattern(root, '**/*.hurl'), '**/node_modules/**', 1);
        await vscode.commands.executeCommand('workbench.action.findInFiles', { query: `{{${from}}}`, filesToInclude: uses.length ? vscode.workspace.asRelativePath(root) : undefined });
    }
}

// ─── Variables & Profiles ────────────────────────────────────────────────────────────

/** Where a variable lives. Files stay the source of truth; the view only edits them. */
type Layer =
    | { kind: 'settings'; root: string; profile?: string }
    | { kind: 'env'; root: string; file: string }
    | { kind: 'secrets'; root: string }
    | { kind: 'cache'; root: string; file: string };

type VarNode =
    | { type: 'project'; root: string }
    | { type: 'profiles'; root: string }
    | { type: 'auth'; root: string }
    | { type: 'profile'; root: string; name: string }
    | { type: 'layer'; layer: Layer; under?: string }
    | { type: 'inherited'; root: string; from: string }
    | { type: 'var'; layer: Layer; name: string; value: string; overriddenIn?: string; overrides?: string }
    | { type: 'empty'; layer: Layer };

function settingsFile(root: string): string {
    return path.join(root, '.hurl', 'settings.json');
}

function dotenvFiles(root: string): string[] {
    try {
        return fs.readdirSync(path.join(root, '.hurl')).filter((f) => /^\.env(\..+)?$/.test(f)).sort();
    } catch {
        return [];
    }
}

function envFiles(root: string): string[] {
    return dotenvFiles(root).filter((f) => capturesOf(f) === undefined);
}

export class VariablesView implements vscode.TreeDataProvider<VarNode>, vscode.Disposable {
    private readonly changed = new vscode.EventEmitter<void>();
    readonly onDidChangeTreeData = this.changed.event;
    private readonly subs: vscode.Disposable[];

    constructor(private readonly secrets: ProjectSecrets, private readonly profiles: ProfilePicker, store: ResultStore, private readonly auth?: AuthManager) {
        const watcher = vscode.workspace.createFileSystemWatcher('**/.hurl/{settings.json,.env*}');
        const refresh = () => this.changed.fire();
        this.subs = [
            watcher, watcher.onDidChange(refresh), watcher.onDidCreate(refresh), watcher.onDidDelete(refresh),
            onFoldersChange(refresh), secrets.onDidChange(refresh), profiles.onDidChange(refresh), store.onDidRecord(refresh),
            ...(auth ? [auth.onDidChange(refresh)] : [])
        ];
    }

    refresh(): void {
        this.changed.fire();
    }

    /**
     * Lists the levels the active file's project sees, nearest first, with how many
     * variables each defines and how many of those a lower level overrides; the chosen
     * level's settings (or first env file) opens.
     */
    async showLevels(arg?: string | vscode.Uri | VarNode): Promise<void> {
        const file = arg instanceof vscode.Uri ? arg.fsPath : typeof arg === 'string' ? arg : vscode.window.activeTextEditor?.document.uri.fsPath;
        const root = arg && typeof arg === 'object' && 'type' in arg && 'root' in arg ? arg.root : file ? projectRoot(file) : (await findProjects())[0];
        if (!root || !fs.existsSync(path.join(root, '.hurl'))) {
            void vscode.window.showWarningMessage('Open a file of a Hurl project (a folder with .hurl/) to see its levels.');
            return;
        }
        const chain = [root, ...inheritedLevels(root).reverse()];
        const items = chain.map((dir, i) => {
            const own = this.ownNames(dir);
            const overridden = [...own].filter((n) => chain.slice(0, i).some((lower) => this.ownNames(lower).has(n)));
            const rel = path.relative(root, path.join(dir, '.hurl')).replace(/\\/g, '/');
            return {
                label: i === 0 ? `$(folder-library) ${path.basename(dir)}` : `$(type-hierarchy-super) ${path.basename(dir)}`,
                description: i === 0 ? 'this project' : i === chain.length - 1 ? `workspace, ${rel}` : rel,
                detail: `${own.size} variable${own.size === 1 ? '' : 's'}${overridden.length ? `, overridden below: ${overridden.join(', ')}` : ''}`,
                dir
            };
        });
        const pick = await vscode.window.showQuickPick(items, { title: 'Hurl levels: the nearest wins', placeHolder: 'Open a level\'s settings' });
        if (!pick) {
            return;
        }
        const settings = settingsFile(pick.dir);
        const target = fs.existsSync(settings) ? settings : envFiles(pick.dir).map((f) => path.join(pick.dir, '.hurl', f))[0];
        if (target) {
            await vscode.window.showTextDocument(vscode.Uri.file(target));
        } else {
            await vscode.commands.executeCommand('revealInExplorer', vscode.Uri.file(path.join(pick.dir, '.hurl')));
        }
    }

    async getChildren(node?: VarNode): Promise<VarNode[]> {
        if (!node) {
            const roots = await findProjects();
            return roots.length === 1 ? this.projectChildren(roots[0]) : roots.map((root) => ({ type: 'project', root }));
        }
        if (node.type === 'project') {
            return this.projectChildren(node.root);
        }
        if (node.type === 'profiles') {
            return readSettings(node.root).profiles.map((name) => ({ type: 'profile', root: node.root, name }));
        }
        if (node.type === 'inherited') {
            // The upper level's own groups, edited in its files, as this project sees them.
            return [
                { type: 'layer', layer: { kind: 'settings', root: node.from }, under: node.root },
                ...envFiles(node.from).map((f): VarNode => ({ type: 'layer', layer: { kind: 'env', root: node.from, file: f }, under: node.root }))
            ];
        }
        if (node.type === 'layer') {
            const vars = (await this.variables(node.layer)).map((v) => this.flag(v, node.under));
            // An empty layer says how to fill it instead of looking broken.
            return vars.length || node.layer.kind === 'cache' ? vars : [{ type: 'empty', layer: node.layer }];
        }
        return [];
    }

    private projectChildren(root: string): VarNode[] {
        const layers: VarNode[] = [
            { type: 'profiles', root },
            { type: 'auth', root },
            { type: 'layer', layer: { kind: 'settings', root } },
            ...readSettings(root).profiles.map((p): VarNode => ({ type: 'layer', layer: { kind: 'settings', root, profile: p } })),
            ...(envFiles(root).length ? envFiles(root) : ['.env']).map((f): VarNode => ({ type: 'layer', layer: { kind: 'env', root, file: f } })),
            { type: 'layer', layer: { kind: 'secrets', root } }
        ];
        for (const file of dotenvFiles(root).filter((f) => capturesOf(f) !== undefined)) {
            layers.push({ type: 'layer', layer: { kind: 'cache', root, file } });
        }
        // Levels above, nearest first: what this project inherits.
        for (const from of inheritedLevels(root).reverse()) {
            layers.push({ type: 'inherited', root, from });
        }
        return layers;
    }

    /** Names a level defines in its settings (base) and env files. */
    private ownNames(root: string): Set<string> {
        const names = new Set(Object.keys(settingsVariables(readText(settingsFile(root)), {})));
        for (const f of envFiles(root)) {
            Object.keys(parseDotenv(readText(path.join(root, '.hurl', f)))).forEach((n) => names.add(n));
        }
        return names;
    }

    /** Marks a variable that a lower level overrides, or that overrides a level above. */
    private flag(v: VarNode, under?: string): VarNode {
        if (v.type !== 'var' || v.layer.kind === 'secrets' || v.layer.kind === 'cache') {
            return v;
        }
        if (under) {
            // Shown under an inherited level: overridden by the project or a level between?
            for (const level of [under, ...inheritedLevels(under).reverse()]) {
                if (level === v.layer.root) {
                    break;
                }
                if (this.ownNames(level).has(v.name)) {
                    return { ...v, overriddenIn: path.relative(v.layer.root, level).replace(/\\/g, '/') || '.' };
                }
            }
            return v;
        }
        const above = inheritedLevels(v.layer.root).reverse().find((l) => this.ownNames(l).has(v.name));
        return above ? { ...v, overrides: path.relative(v.layer.root, path.join(above, '.hurl')).replace(/\\/g, '/') } : v;
    }

    private async variables(layer: Layer): Promise<VarNode[]> {
        const show = (v: unknown) => (typeof v === 'string' ? v : JSON.stringify(v));
        switch (layer.kind) {
            case 'settings':
                return Object.entries(settingsVariables(readText(settingsFile(layer.root)), { profile: layer.profile }))
                    .map(([name, v]) => ({ type: 'var', layer, name, value: show(v) }));
            case 'env':
            case 'cache':
                return Object.entries(parseDotenv(readText(path.join(layer.root, '.hurl', layer.file))))
                    .map(([name, value]) => ({ type: 'var', layer, name, value }));
            case 'secrets': {
                const stored = await this.secrets.all(layer.root);
                const names = [...new Set([...readSettings(layer.root).requiredSecrets, ...Object.keys(stored)])];
                return names.map((name) => ({ type: 'var', layer, name, value: name in stored ? 'set' : 'missing' }));
            }
        }
    }

    /** The project's auth: method and token state, or a way to set it up. */
    private async authItem(root: string): Promise<vscode.TreeItem> {
        const item = new vscode.TreeItem('Auth');
        item.iconPath = new vscode.ThemeIcon('shield');
        if (!this.auth?.hasAuth(root)) {
            item.description = 'none';
            item.tooltip = 'No auth in .hurl/settings.json. Click to set it up: OAuth 2, API key, Basic, JWT, AWS SigV4 and more.';
            item.contextValue = 'hurlAuth.none';
            item.command = { command: 'hurl.auth.configure', title: 'Configure Auth', arguments: [root] };
            return item;
        }
        const s = await this.auth.status(root);
        const d = describeAuth(s);
        item.description = d.text.replace(/^\$\(key\) /, '');
        item.tooltip = d.tooltip;
        item.iconPath = new vscode.ThemeIcon(d.warning ? 'warning' : 'shield');
        item.contextValue = s.method === 'oauth2' ? 'hurlAuth.oauth2' : 'hurlAuth';
        item.command = s.method === 'oauth2'
            ? { command: 'hurl.auth.signIn', title: 'Sign In', arguments: [root] }
            : { command: 'hurl.auth.configure', title: 'Configure Auth', arguments: [root] };
        return item;
    }

    getTreeItem(node: VarNode): vscode.TreeItem | Thenable<vscode.TreeItem> {
        switch (node.type) {
            case 'project':
                return projectItem(node.root);
            case 'profiles': {
                const active = this.profiles.forRoot(node.root);
                const item = new vscode.TreeItem('Profile', readSettings(node.root).profiles.length ? vscode.TreeItemCollapsibleState.Collapsed : vscode.TreeItemCollapsibleState.None);
                item.description = active ?? 'default';
                item.iconPath = new vscode.ThemeIcon('server-environment');
                item.tooltip = 'The profile this project\'s runs use. Profiles live under "profiles" in .hurl/settings.json.';
                item.contextValue = 'hurlProfiles';
                item.command = { command: 'hurl.selectProfile', title: 'Select Profile', arguments: [node.root] };
                return item;
            }
            case 'auth':
                return this.authItem(node.root);
            case 'profile': {
                const active = this.profiles.forRoot(node.root) === node.name;
                const item = new vscode.TreeItem(node.name);
                item.iconPath = new vscode.ThemeIcon(active ? 'check' : 'circle-outline');
                item.description = active ? 'active' : undefined;
                item.contextValue = 'hurlProfile';
                item.command = { command: 'hurl.profile.use', title: 'Use Profile', arguments: [node] };
                return item;
            }
            case 'layer': {
                const l = node.layer;
                const profile = l.kind === 'cache' ? capturesOf(l.file) : undefined;
                const labels: Record<Layer['kind'], [string, string, string]> = {
                    settings: [l.kind === 'settings' && l.profile ? `Profile "${l.profile}"` : 'Shared variables', 'settings.json', 'symbol-variable'],
                    env: [l.kind === 'env' ? l.file : '.env', l.kind === 'env' && /local/.test(l.file) ? 'only on this machine' : 'environment file', 'file'],
                    secrets: ['Secrets', 'OS keychain', 'key'],
                    cache: [profile ? `Captured values, "${profile}"` : 'Captured values', `${l.kind === 'cache' ? l.file : ''}, from the last runs`, 'history']
                };
                const [label, description, icon] = labels[l.kind];
                const item = new vscode.TreeItem(label, l.kind === 'cache' ? vscode.TreeItemCollapsibleState.Collapsed : vscode.TreeItemCollapsibleState.Expanded);
                item.description = description;
                item.iconPath = new vscode.ThemeIcon(icon);
                item.contextValue = `hurlLayer.${l.kind}`;
                return item;
            }
            case 'empty': {
                const item = new vscode.TreeItem(node.layer.kind === 'secrets' ? 'No secrets yet' : 'No variables yet');
                item.description = 'click to add';
                item.iconPath = new vscode.ThemeIcon('add');
                item.tooltip = node.layer.kind === 'secrets'
                    ? 'Secrets are kept in the OS keychain, never in the repo. Click to add one.'
                    : 'Click to add a variable here, or right-click the group above.';
                item.command = { command: 'hurl.var.add', title: 'Add Variable', arguments: [{ type: 'layer', layer: node.layer }] };
                return item;
            }
            case 'inherited': {
                const rel = path.relative(node.root, node.from).replace(/\\/g, '/');
                const item = new vscode.TreeItem(`Inherited from ${path.basename(node.from)}`, vscode.TreeItemCollapsibleState.Collapsed);
                item.description = `${rel}/.hurl`;
                item.iconPath = new vscode.ThemeIcon('type-hierarchy-super');
                item.tooltip = 'Variables of a workspace level above this project. The nearest level wins; this project\'s own values override these.';
                item.contextValue = 'hurlInherited';
                return item;
            }
            case 'var': {
                const item = new vscode.TreeItem(node.name);
                const secret = node.layer.kind === 'secrets';
                item.description = node.overriddenIn ? `${node.value} (overridden in ${node.overriddenIn})` : node.overrides ? `${node.value} (overrides ${node.overrides})` : node.value;
                item.iconPath = new vscode.ThemeIcon(secret ? (node.value === 'set' ? 'lock' : 'warning') : node.overriddenIn ? 'debug-step-over' : 'symbol-variable');
                item.tooltip = new vscode.MarkdownString(`\`{{${node.name}}}\`${secret ? '' : ` = \`${node.value}\``}${node.overriddenIn ? `\n\nOverridden in \`${node.overriddenIn}\`.` : ''}${node.overrides ? `\n\nOverrides the value in \`${node.overrides}\`.` : ''}`);
                item.contextValue = `hurlVar.${node.layer.kind}`;
                if (node.layer.kind !== 'cache') {
                    item.command = { command: 'hurl.var.edit', title: 'Edit Value', arguments: [node] };
                }
                return item;
            }
        }
    }

    // Commands. Each reads the file, changes one thing and writes it back.

    /** The variables a layer's file sets, as text. */
    private valuesIn(layer: Layer): Record<string, string> {
        if (layer.kind === 'settings') {
            const vars = settingsVariables(readText(settingsFile(layer.root)), { profile: layer.profile });
            return Object.fromEntries(Object.entries(vars).map(([k, v]) => [k, typeof v === 'string' ? v : JSON.stringify(v)]));
        }
        return layer.kind === 'env' ? parseDotenv(readText(path.join(layer.root, '.hurl', layer.file))) : {};
    }

    /** Adds a variable; `node.name` (from a quick fix) skips asking for the name. */
    async add(node?: VarNode & { name?: string }): Promise<void> {
        const layer = node?.type === 'layer' ? node.layer : node?.type === 'var' ? node.layer : await this.pickLayer();
        if (!layer || layer.kind === 'cache') {
            return;
        }
        const name = node?.type === 'layer' && node.name ? node.name : await askName('New variable');
        if (!name) {
            return;
        }
        if (layer.kind === 'secrets') {
            await this.writeSecret(layer.root, name);
            return;
        }
        // Taken here: this changes its value, so show it.
        const old = this.valuesIn(layer)[name];
        const value = await vscode.window.showInputBox({ title: old === undefined ? `Value of ${name}` : `${name} is already set. New value`, value: old, prompt: layer.kind === 'settings' ? 'Numbers and true/false are stored as such' : undefined });
        if (value !== undefined) {
            await this.write(layer, name, value);
        }
    }

    async edit(node: VarNode): Promise<void> {
        if (node.type !== 'var' || node.layer.kind === 'cache') {
            return;
        }
        if (node.layer.kind === 'secrets') {
            await this.writeSecret(node.layer.root, node.name);
            return;
        }
        const value = await vscode.window.showInputBox({ title: `Value of ${node.name}`, value: node.value });
        if (value !== undefined) {
            await this.write(node.layer, node.name, value);
        }
    }

    async rename(node: VarNode): Promise<void> {
        if (node.type !== 'var' || node.layer.kind === 'secrets' || node.layer.kind === 'cache') {
            return;
        }
        const l = node.layer;
        const to = await askName(`Rename ${node.name}`, node.name, Object.keys(this.valuesIn(l)));
        if (!to || to === node.name) {
            return;
        }
        if (l.kind === 'settings') {
            await editText(settingsFile(l.root), (text) => renameSettingsVariable(text, { profile: l.profile }, node.name, to));
        } else {
            const file = path.join(l.root, '.hurl', l.file);
            await editText(file, (text) => renameDotenv(text, node.name, to));
        }
        void findVariableUses(l.root, node.name, to);
        this.refresh();
    }

    async remove(node: VarNode): Promise<void> {
        if (node.type !== 'var') {
            return;
        }
        const l = node.layer;
        if (l.kind === 'secrets') {
            const required = readSettings(l.root).requiredSecrets.includes(node.name);
            const ok = await vscode.window.showWarningMessage(
                `Delete secret ${node.name} from your keychain?`,
                { modal: true, detail: required ? `settings.json still lists ${node.name} as required, so runs will ask for it and teammates are prompted to set it. Choose "Delete and Stop Requiring" if the project no longer uses it.` : undefined },
                'Delete', ...(required ? ['Delete and Stop Requiring'] : []));
            if (ok === 'Delete' || ok === 'Delete and Stop Requiring') {
                await this.secrets.removeName(l.root, node.name);
                if (ok === 'Delete and Stop Requiring') {
                    await editText(settingsFile(l.root), (text) => unrequireSecret(text, node.name));
                }
                this.refresh();
            }
            return;
        }
        const ok = await vscode.window.showWarningMessage(`Delete ${node.name}?`, { modal: true }, 'Delete');
        if (ok !== 'Delete') {
            return;
        }
        if (l.kind === 'settings') {
            await editText(settingsFile(l.root), (text) => removeSettingsVariable(text, { profile: l.profile }, node.name));
        } else if (l.kind === 'env' || l.kind === 'cache') {
            const file = path.join(l.root, '.hurl', l.file);
            await editText(file, (text) => removeDotenv(text, node.name));
        }
        this.refresh();
    }

    async copyReference(node: VarNode): Promise<void> {
        if (node.type === 'var') {
            await vscode.env.clipboard.writeText(`{{${node.name}}}`);
            vscode.window.setStatusBarMessage(`Copied {{${node.name}}}`, 2000);
        }
    }

    async openFile(node: VarNode): Promise<void> {
        const l = node.type === 'layer' || node.type === 'var' ? node.layer : undefined;
        if (!l || l.kind === 'secrets') {
            return;
        }
        const file = l.kind === 'settings' ? settingsFile(l.root) : path.join(l.root, '.hurl', l.file);
        if (!fs.existsSync(file)) {
            await writeText(file, l.kind === 'settings' ? '{\n}\n' : '');
        }
        const doc = await vscode.workspace.openTextDocument(file);
        const line = node.type === 'var' ? doc.getText().split('\n').findIndex((t) => t.includes(node.name)) : -1;
        const pos = new vscode.Position(Math.max(line, 0), 0);
        await vscode.window.showTextDocument(doc, { selection: new vscode.Range(pos, pos) });
    }

    async clearCache(node: VarNode): Promise<void> {
        if (node.type === 'layer' && node.layer.kind === 'cache') {
            await fs.promises.rm(path.join(node.layer.root, '.hurl', node.layer.file), { force: true });
            this.refresh();
        }
    }

    async addProfile(node?: VarNode): Promise<void> {
        const root = node && 'root' in node ? node.root : node?.type === 'layer' ? node.layer.root : await targetProject('Add a profile to which project?');
        if (!root) {
            return;
        }
        const name = await askName('New profile', '', ownProfiles(root), 'already a profile', 'Its variables replace the shared ones while it is selected');
        if (name) {
            await editText(settingsFile(root), (text) => addProfile(text, name));
            this.refresh();
        }
    }

    async renameProfile(node: VarNode): Promise<void> {
        if (node.type !== 'profile') {
            return;
        }
        const to = await askName(`Rename profile ${node.name}`, node.name, ownProfiles(node.root), 'already a profile', '');
        if (to && to !== node.name) {
            await editText(settingsFile(node.root), (text) => renameProfile(text, node.name, to));
            // What its runs captured, and their cookies, go with it.
            const files = (name: string) => profileFiles(name).map((f) => path.join(node.root, '.hurl', f));
            const from = files(node.name);
            for (const [i, file] of files(to).entries()) {
                await fs.promises.rm(file, { force: true });
                if (fs.existsSync(from[i])) {
                    await fs.promises.rename(from[i], file);
                }
            }
            if (this.profiles.forRoot(node.root) === node.name) {
                await this.profiles.setForRoot(node.root, to);
            }
        }
    }

    async removeProfile(node: VarNode): Promise<void> {
        if (node.type !== 'profile') {
            return;
        }
        const ok = await vscode.window.showWarningMessage(`Delete profile ${node.name} and its variables?`, { modal: true }, 'Delete');
        if (ok === 'Delete') {
            await editText(settingsFile(node.root), (text) => removeProfile(text, node.name));
            for (const file of profileFiles(node.name)) {
                await fs.promises.rm(path.join(node.root, '.hurl', file), { force: true });
            }
            if (this.profiles.forRoot(node.root) === node.name) {
                await this.profiles.setForRoot(node.root, undefined);
            }
        }
    }

    async useProfile(node: VarNode): Promise<void> {
        if (node.type === 'profile') {
            const active = this.profiles.forRoot(node.root) === node.name;
            await this.profiles.setForRoot(node.root, active ? undefined : node.name);
        }
    }

    private async pickLayer(): Promise<Layer | undefined> {
        const root = await targetProject('Add a variable to which project?');
        if (!root) {
            if (!(await findProjects()).length) {
                void vscode.window.showInformationMessage('Create a Hurl project first.');
            }
            return undefined;
        }
        const options: (vscode.QuickPickItem & { layer: Layer })[] = [
            { label: 'Shared variables', description: 'settings.json', layer: { kind: 'settings', root } },
            ...readSettings(root).profiles.map((p) => ({ label: `Profile "${p}"`, description: 'settings.json', layer: { kind: 'settings', root, profile: p } as Layer })),
            ...['.env', '.env.local'].map((f) => ({ label: f, description: f === '.env.local' ? 'only on this machine' : 'environment file', layer: { kind: 'env', root, file: f } as Layer })),
            { label: 'Secret', description: 'OS keychain', layer: { kind: 'secrets', root } }
        ];
        return (await vscode.window.showQuickPick(options, { title: 'Where should the variable live?' }))?.layer;
    }

    private async write(layer: Layer, name: string, value: string): Promise<void> {
        if (layer.kind === 'settings') {
            await editText(settingsFile(layer.root), (text) => setSettingsVariable(text, { profile: layer.profile }, name, typedValue(value)));
        } else if (layer.kind === 'env') {
            const file = path.join(layer.root, '.hurl', layer.file);
            await editText(file, (text) => setDotenv(text, name, value));
        }
        this.refresh();
    }

    private async writeSecret(root: string, name: string): Promise<void> {
        if (!isValidSecretName(name)) {
            return;
        }
        const value = await vscode.window.showInputBox({ title: `Secret ${name}`, prompt: 'Stored in your OS keychain for this project. Hurl redacts it in all output.', password: true, ignoreFocusOut: true });
        if (value === undefined) {
            return;
        }
        await this.secrets.store(root, name, value);
        // Teammates get asked for it too: record the name (never the value) in settings.json.
        await editText(settingsFile(root), (text) => requireSecret(text, name));
    }

    dispose(): void {
        this.subs.forEach((s) => s.dispose());
        this.changed.dispose();
    }
}

// ─── Scripts ─────────────────────────────────────────────────────────────────────────

type ScriptNode =
    | { type: 'project'; root: string }
    | { type: 'script'; root: string; file: string }
    | { type: 'use'; file: string; line: number; phase: string };

export class ScriptsView implements vscode.TreeDataProvider<ScriptNode>, vscode.Disposable {
    private readonly changed = new vscode.EventEmitter<void>();
    readonly onDidChangeTreeData = this.changed.event;
    private readonly subs: vscode.Disposable[];

    constructor() {
        const watcher = vscode.workspace.createFileSystemWatcher('**/{.hurl/scripts/*.js,*.hurl}');
        const refresh = () => this.changed.fire();
        this.subs = [watcher, watcher.onDidCreate(refresh), watcher.onDidDelete(refresh), watcher.onDidChange(refresh), onFoldersChange(refresh)];
    }

    refresh(): void {
        this.changed.fire();
    }

    private scripts(root: string): ScriptNode[] {
        const dir = path.join(root, '.hurl', 'scripts');
        try {
            return fs.readdirSync(dir).filter((f) => /\.m?js$/.test(f)).sort().map((f) => ({ type: 'script', root, file: path.join(dir, f) }));
        } catch {
            return [];
        }
    }

    async getChildren(node?: ScriptNode): Promise<ScriptNode[]> {
        if (!node) {
            const roots = await findProjects();
            return roots.length === 1 ? this.scripts(roots[0]) : roots.map((root) => ({ type: 'project', root }));
        }
        if (node.type === 'project') {
            return this.scripts(node.root);
        }
        if (node.type === 'script') {
            const name = path.basename(node.file);
            const uses: ScriptNode[] = [];
            for (const u of await findHurlFiles()) {
                if (projectRoot(u.fsPath) !== node.root) {
                    continue;
                }
                readText(u.fsPath).split('\n').forEach((l, i) => {
                    const m = /^\s*#\s*@(before|after)\s+(\S+)/.exec(l);
                    if (m && path.basename(m[2]) === name) {
                        uses.push({ type: 'use', file: u.fsPath, line: i, phase: m[1] });
                    }
                });
            }
            return uses;
        }
        return [];
    }

    getTreeItem(node: ScriptNode): vscode.TreeItem {
        if (node.type === 'project') {
            return projectItem(node.root);
        }
        if (node.type === 'script') {
            const item = new vscode.TreeItem(vscode.Uri.file(node.file), vscode.TreeItemCollapsibleState.Collapsed);
            // Expandable items with a resourceUri get a folder icon unless told otherwise.
            item.iconPath = vscode.ThemeIcon.File;
            item.contextValue = 'hurlScript';
            item.command = { command: 'vscode.open', title: 'Open', arguments: [vscode.Uri.file(node.file)] };
            return item;
        }
        const item = new vscode.TreeItem(`${path.basename(node.file)}:${node.line + 1}`);
        item.description = `@${node.phase}`;
        item.iconPath = new vscode.ThemeIcon('symbol-event');
        const pos = new vscode.Position(node.line, 0);
        item.command = { command: 'vscode.open', title: 'Go to Use', arguments: [vscode.Uri.file(node.file), { selection: new vscode.Range(pos, pos) }] };
        return item;
    }

    async create(node?: ScriptNode): Promise<void> {
        const root = node && 'root' in node ? node.root : await targetProject('Add a script to which project?');
        if (!root) {
            if (!(await findProjects()).length) {
                void vscode.window.showInformationMessage('Create a Hurl project first.');
            }
            return;
        }
        const phase = (await vscode.window.showQuickPick([
            { label: 'before', description: 'runs before the request: sign it, set variables' },
            { label: 'after', description: 'runs after the response: check it, capture values' }
        ], { title: 'New script hook' }))?.label as 'before' | 'after' | undefined;
        if (!phase) {
            return;
        }
        const typed = await vscode.window.showInputBox({ title: 'Script name', value: phase === 'before' ? 'sign.js' : 'check.js', validateInput: (v) => (/^[\w.-]+$/.test(v.trim()) ? undefined : 'Letters, digits, ., - and _') });
        if (!typed) {
            return;
        }
        const name = /\.m?js$/.test(typed.trim()) ? typed.trim() : `${typed.trim()}.js`;
        const file = path.join(root, '.hurl', 'scripts', name);
        if (!fs.existsSync(file)) {
            await writeText(file, hookTemplate(phase));
        }
        await vscode.window.showTextDocument(vscode.Uri.file(file));
        this.refresh();
    }

    async attach(node: ScriptNode): Promise<void> {
        if (node.type !== 'script') {
            return;
        }
        const name = path.basename(node.file);
        const picks: (vscode.QuickPickItem & { file: string; line: number })[] = [];
        for (const u of await findHurlFiles()) {
            if (projectRoot(u.fsPath) !== node.root) {
                continue;
            }
            for (const e of parseEntries(currentText(u.fsPath))) {
                picks.push({ label: `${e.method} ${e.url}`, description: `${vscode.workspace.asRelativePath(u, false)}:${e.line + 1}`, file: u.fsPath, line: e.line });
            }
        }
        const target = await vscode.window.showQuickPick(picks, { title: `Run ${name} for which request?`, matchOnDescription: true });
        if (!target) {
            return;
        }
        let phase = scriptPhase(readText(node.file), name);
        if (!phase) {
            phase = (await vscode.window.showQuickPick(
                [
                    { label: 'After the response', value: 'after' as const },
                    { label: 'Before the request', value: 'before' as const },
                    { label: 'When the request fails', value: 'onError' as const }
                ],
                { title: `When should ${name} run?` }
            ))?.value;
            if (!phase) {
                return;
            }
        }
        await writeText(target.file, attachHook(currentText(target.file), target.line, phase, name));
        const pos = new vscode.Position(target.line, 0);
        await vscode.window.showTextDocument(vscode.Uri.file(target.file), { selection: new vscode.Range(pos, pos) });
        this.refresh();
    }

    async remove(node: ScriptNode): Promise<void> {
        if (node.type !== 'script') {
            return;
        }
        const uses = (await this.getChildren(node)).length;
        const name = path.basename(node.file);
        // Remote SSH, Dev Containers, WSL and code-server have no trash: deleting to it fails there.
        const permanent = vscode.env.remoteName !== undefined;
        const ok = await vscode.window.showWarningMessage(
            `Delete ${name}?${uses ? ` ${uses} request${uses === 1 ? '' : 's'} still use${uses === 1 ? 's' : ''} it.` : ''}`,
            { modal: true, detail: permanent ? 'There is no trash on this remote, so the file is deleted permanently.' : undefined },
            'Delete'
        );
        if (ok !== 'Delete') {
            return;
        }
        const uri = vscode.Uri.file(node.file);
        try {
            await vscode.workspace.fs.delete(uri, { useTrash: !permanent });
        } catch (e) {
            // A local disk can lack a trash too (a network share, a minimal Linux desktop).
            if (permanent || !fs.existsSync(node.file)) {
                throw e;
            }
            const again = await vscode.window.showWarningMessage(
                `${name} can't be moved to the trash.`, { modal: true, detail: 'Delete it permanently instead?' }, 'Delete Permanently');
            if (again !== 'Delete Permanently') {
                return;
            }
            await vscode.workspace.fs.delete(uri);
        }
        this.refresh();
    }

    dispose(): void {
        this.subs.forEach((s) => s.dispose());
        this.changed.dispose();
    }
}

// ─── Responses: this session's runs, each project's cached last results, run history ──


type Origin = 'session' | 'cache' | 'history';

type ResponseNode =
    | { type: 'group'; label: Origin }
    | { type: 'run'; run: RunResult }
    | { type: 'cacheFile'; file: string; source: string }
    /** One .hurl file's folder in .hurl/history/. */
    | { type: 'historyFile'; root: string; dir: string; source: string }
    /** One recorded run of a file. */
    | { type: 'historyRun'; root: string; file: string; source: string; pinned: boolean }
    | { type: 'entry'; file: string; entry: HurlEntryResult; run?: RunResult; origin?: Origin; when?: string; id?: string };

/** A recorded response of one request, from any origin, for comparing. */
interface Recorded { entry: HurlEntryResult; when: string; id: string; origin: Origin; at?: number }

/**
 * Drops the copies: a session run is also in history, and the latest run is also the cache.
 * Copies come from different origins, look the same and were recorded within seconds.
 */
function distinct<T extends { origin: Origin; at?: number }>(items: T[], sig: (x: T) => string): T[] {
    const kept: T[] = [];
    for (const x of items) {
        const copy = kept.some((y) => y.origin !== x.origin && sig(y) === sig(x)
            && (x.at === undefined || y.at === undefined || Math.abs(x.at - y.at) < 5000));
        if (!copy) {
            kept.push(x);
        }
    }
    return kept;
}

const HISTORY = `${path.sep}.hurl${path.sep}history${path.sep}`;
const CACHE = `${path.sep}.hurl${path.sep}cache${path.sep}`;


function failed(e: HurlEntryResult): boolean {
    return entryFailed(e);
}

/** When a history run was recorded, from its file name (`20261215T010203123Z.json`). */
export function historyStamp(file: string): Date | undefined {
    const m = /^(\d{4})(\d\d)(\d\d)T(\d\d)(\d\d)(\d\d)(\d{3})Z/.exec(path.basename(file));
    return m ? new Date(`${m[1]}-${m[2]}-${m[3]}T${m[4]}:${m[5]}:${m[6]}.${m[7]}Z`) : undefined;
}

/** The same response seen twice (a session run is also in history and the cache) compares equal. */
function signature(e: HurlEntryResult): string {
    const res = e.calls.at(-1)?.response;
    return `${e.time}|${res?.status}|${sameJson(res?.bodyText) ?? res?.bodyBase64 ?? ''}`;
}

/** A JSON body as one compact text: the cache and history keep JSON as JSON, a run as sent. */
function sameJson(text: string | undefined): string | undefined {
    if (text === undefined) {
        return undefined;
    }
    try {
        return JSON.stringify(JSON.parse(text));
    } catch {
        return text;
    }
}


const pinsFile = (root: string) => path.join(root, '.hurl', 'history', 'pins.json');
const historyRel = (root: string, file: string) => path.relative(path.join(root, '.hurl', 'history'), file).split(path.sep).join('/');

function readPins(root: string): string[] {
    try {
        const v = JSON.parse(readText(pinsFile(root))) as { pinned?: unknown };
        return Array.isArray(v.pinned) ? v.pinned.filter((p): p is string => typeof p === 'string') : [];
    } catch {
        return [];
    }
}

async function writePins(root: string, pinned: string[]): Promise<void> {
    await writeText(pinsFile(root), `${JSON.stringify({ pinned: [...new Set(pinned)].sort() }, null, 2)}\n`);
}

/** A run of one file, from any origin, for "Compare Runs…". */
interface RunChoice { label: string; description: string; entries: HurlEntryResult[]; id: string; origin: Origin; at?: number }

export class ResponsesView implements vscode.TreeDataProvider<ResponseNode>, vscode.Disposable {
    static readonly HISTORY = 50;
    private readonly changed = new vscode.EventEmitter<void>();
    readonly onDidChangeTreeData = this.changed.event;
    private readonly runs: RunResult[] = [];
    private readonly subs: vscode.Disposable[];
    readonly docs = responseDocs;

    constructor(private readonly store: ResultStore) {
        const refresh = () => this.changed.fire();
        const cache = vscode.workspace.createFileSystemWatcher('**/.hurl/cache/**/*.hurl.json');
        const history = vscode.workspace.createFileSystemWatcher('**/.hurl/history/**');
        this.subs = [
            store.onDidRecord((r) => {
                this.runs.unshift(r);
                this.runs.length = Math.min(this.runs.length, ResponsesView.HISTORY);
                refresh();
            }),
            cache, cache.onDidChange(refresh), cache.onDidCreate(refresh), cache.onDidDelete(refresh),
            history, history.onDidCreate(refresh), history.onDidDelete(refresh), history.onDidChange(refresh),
            vscode.workspace.registerTextDocumentContentProvider(ResponseDocs.scheme, responseDocs),
            store.onDidChange((file) => responseDocs.refresh(file, (line) => store.get(file, line)))
        ];
    }

    async getChildren(node?: ResponseNode): Promise<ResponseNode[]> {
        if (!node) {
            // Only the groups that hold something; with none, the view's welcome text shows.
            const groups: ResponseNode[] = [{ type: 'group', label: 'session' }, { type: 'group', label: 'cache' }, { type: 'group', label: 'history' }];
            const filled = await Promise.all(groups.map(async (g) => (await this.getChildren(g)).length > 0));
            return groups.filter((_, i) => filled[i]);
        }
        if (node.type === 'group' && node.label === 'session') {
            return this.runs.map((run) => ({ type: 'run', run }));
        }
        if (node.type === 'group' && node.label === 'cache') {
            const files = await vscode.workspace.findFiles('**/.hurl/cache/**/*.hurl.json', '**/node_modules/**', 500);
            return files.map((u) => {
                const rel = u.fsPath.split(CACHE);
                const source = path.join(rel[0], rel[1]?.replace(/\.json$/, '') ?? '');
                return { type: 'cacheFile' as const, file: u.fsPath, source };
            }).sort((a, b) => a.source.localeCompare(b.source));
        }
        if (node.type === 'group') {
            return this.historyFiles();
        }
        if (node.type === 'historyFile') {
            const pins = new Set(readPins(node.root));
            const folder = path.join(node.root, '.hurl', 'history', node.dir);
            let names: string[] = [];
            try {
                names = fs.readdirSync(folder).filter((n) => n.endsWith('.json'));
            } catch {
                // Deleted meanwhile.
            }
            return names.sort().reverse().map((n) => {
                const file = path.join(folder, n);
                return { type: 'historyRun' as const, root: node.root, file, source: node.source, pinned: pins.has(historyRel(node.root, file)) };
            });
        }
        if (node.type === 'historyRun') {
            const when = historyStamp(node.file)?.toLocaleString() ?? path.basename(node.file);
            return readRecordedRun(node.root, node.file).map((entry) => ({ type: 'entry', file: node.source, entry, origin: 'history', when, id: `h:${node.file}` }));
        }
        if (node.type === 'run') {
            return node.run.files.flatMap((f) => f.entries.map((entry) => ({ type: 'entry' as const, file: path.resolve(path.dirname(node.run.file), f.filename), entry, run: node.run, origin: 'session' as const, when: node.run.finishedAt.toLocaleTimeString(), id: `s:${+node.run.finishedAt}` })));
        }
        if (node.type === 'cacheFile') {
            try {
                const doc = parseJson(readText(node.file)) as { entries?: CacheEntry[] };
                return (doc.entries ?? []).map((e) => ({ type: 'entry', file: node.source, entry: fromCache(e), origin: 'cache', when: 'cache', id: 'c' }));
            } catch {
                return [];
            }
        }
        return [];
    }

    getTreeItem(node: ResponseNode): vscode.TreeItem {
        if (node.type === 'group') {
            const [title, description, icon] = {
                session: ['This session', `${this.runs.length} run${this.runs.length === 1 ? '' : 's'}`, 'history'],
                cache: ['Last results (cache)', '.hurl/cache/', 'database'],
                history: ['Run history', '.hurl/history/', 'archive']
            }[node.label];
            const item = new vscode.TreeItem(title, node.label === 'history' ? vscode.TreeItemCollapsibleState.Collapsed : vscode.TreeItemCollapsibleState.Expanded);
            item.description = description;
            item.iconPath = new vscode.ThemeIcon(icon);
            item.contextValue = `hurlGroup.${node.label}`;
            if (node.label === 'history') {
                item.tooltip = 'The last runs of each file (hurl settings: history.maxRuns, history.maxSizeMb). Pinned runs are kept until unpinned.';
            }
            return item;
        }
        if (node.type === 'run') {
            const entries = node.run.files.flatMap((f) => f.entries);
            const bad = entries.filter(failed).length;
            // With no entries: every request skipped by its [Options], or a file Hurl can't read.
            const ran = entries.length > 0 || node.run.exitCode === 0;
            const item = new vscode.TreeItem(path.basename(node.run.file), entries.length ? vscode.TreeItemCollapsibleState.Collapsed : vscode.TreeItemCollapsibleState.None);
            item.description = `${entries.length ? `${entries.length} request${entries.length === 1 ? '' : 's'}${bad ? `, ${bad} failed` : ''}` : ran ? 'nothing sent' : 'did not run'} · ${node.run.finishedAt.toLocaleTimeString()}`;
            item.iconPath = new vscode.ThemeIcon(ran && !bad ? 'pass' : 'error', new vscode.ThemeColor(ran && !bad ? 'testing.iconPassed' : 'testing.iconFailed'));
            item.tooltip = node.run.stderr.trim() || node.run.file;
            item.contextValue = 'hurlRun';
            if (!entries.length) {
                item.command = { command: 'hurl.showLog', title: 'Show Log' };
            }
            return item;
        }
        if (node.type === 'cacheFile' || node.type === 'historyFile') {
            const item = new vscode.TreeItem(path.basename(node.source), vscode.TreeItemCollapsibleState.Collapsed);
            const dir = vscode.workspace.asRelativePath(path.dirname(node.source), false);
            item.description = dir && dir !== path.dirname(node.source) ? dir : undefined;
            item.resourceUri = vscode.Uri.file(node.source);
            item.iconPath = vscode.ThemeIcon.File;
            item.contextValue = node.type === 'cacheFile' ? 'hurlCacheFile' : 'hurlHistoryFile';
            return item;
        }
        if (node.type === 'historyRun') {
            const entries = readRecordedRun(node.root, node.file);
            const bad = entries.filter(failed).length;
            const when = historyStamp(node.file);
            const item = new vscode.TreeItem(when ? when.toLocaleString() : path.basename(node.file), entries.length ? vscode.TreeItemCollapsibleState.Collapsed : vscode.TreeItemCollapsibleState.None);
            item.description = `${entries.length} request${entries.length === 1 ? '' : 's'}${bad ? `, ${bad} failed` : ''}${node.pinned ? ' · pinned' : ''}`;
            item.iconPath = node.pinned ? new vscode.ThemeIcon('pinned') : new vscode.ThemeIcon(bad ? 'error' : 'pass', new vscode.ThemeColor(bad ? 'testing.iconFailed' : 'testing.iconPassed'));
            item.tooltip = vscode.workspace.asRelativePath(node.file, false);
            item.contextValue = node.pinned ? 'hurlHistoryRun.pinned' : 'hurlHistoryRun';
            return item;
        }
        const call = node.entry.calls.at(-1);
        const label = call ? `${call.response.status} ${call.request.method} ${call.request.url}` : `line ${node.entry.line}: no response`;
        const item = new vscode.TreeItem(label);
        item.description = `${node.entry.time} ms`;
        item.iconPath = new vscode.ThemeIcon(failed(node.entry) ? 'error' : 'pass', new vscode.ThemeColor(failed(node.entry) ? 'testing.iconFailed' : 'testing.iconPassed'));
        item.tooltip = `${path.basename(node.file)}, line ${node.entry.line}`;
        item.contextValue = `hurlResponse.${this.origin(node)}`;
        item.command = { command: 'hurl.responses.openResponse', title: 'Open Response', arguments: [node] };
        return item;
    }

    private origin(node: Extract<ResponseNode, { type: 'entry' }>): Origin {
        return node.origin ?? (node.run ? 'session' : 'cache');
    }

    private idOf(node: Extract<ResponseNode, { type: 'entry' }>): string {
        return node.id ?? (node.run ? `s:${+node.run.finishedAt}` : 'c');
    }

    /** Each .hurl file with recorded runs, from every project's .hurl/history/. */
    private async historyFiles(): Promise<ResponseNode[]> {
        const files = await vscode.workspace.findFiles('**/.hurl/history/**/*.json', '**/node_modules/**', 5000);
        const seen = new Map<string, ResponseNode>();
        for (const u of files) {
            const [root, rel] = u.fsPath.split(HISTORY);
            if (!rel || rel.startsWith(`bodies${path.sep}`) || !rel.includes(path.sep)) {
                continue;
            }
            const dir = path.dirname(rel);
            const key = path.join(root, dir);
            if (!seen.has(key)) {
                seen.set(key, { type: 'historyFile', root, dir, source: path.join(root, dir) });
            }
        }
        return [...seen.values()].sort((a, b) => (a as { source: string }).source.localeCompare((b as { source: string }).source));
    }

    /** The .hurl file a node is about. */
    private sourceOf(node: ResponseNode): string | undefined {
        switch (node?.type) {
            case 'run': return node.run.file;
            case 'cacheFile': case 'historyFile': case 'historyRun': return node.source;
            case 'entry': return node.file;
            default: return undefined;
        }
    }

    open(node: ResponseNode): void {
        if (node?.type === 'entry') {
            ResponsePanel.show({ file: node.file, line: node.entry.line, result: node.entry }, false);
        }
    }

    /** Runs the file again (or, for one response, that request). */
    async rerun(node?: ResponseNode): Promise<void> {
        node ??= await this.pickRun('Run again');
        if (!node) {
            return;
        }
        const file = this.sourceOf(node);
        if (!file) {
            return;
        }
        if (!fs.existsSync(file)) {
            void vscode.window.showWarningMessage(`${path.basename(file)} no longer exists.`);
            return;
        }
        if (node.type === 'entry') {
            const line = requestLineNow(currentText(file), node.entry);
            if (line === undefined) {
                void vscode.window.showWarningMessage(`${path.basename(file)} no longer has this request, so it was not sent.`);
                return;
            }
            await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(file), line);
        } else {
            await vscode.commands.executeCommand('hurl.runFile', vscode.Uri.file(file));
        }
    }

    /** Opens the .hurl file, at the request for one response. */
    async openFile(node?: ResponseNode): Promise<void> {
        node ??= await this.pickRun('Open the file of a run');
        if (!node) {
            return;
        }
        const file = this.sourceOf(node);
        if (!file) {
            return;
        }
        const line = node.type === 'entry' ? Math.max((requestLineNow(currentText(file), node.entry) ?? node.entry.line) - 1, 0) : 0;
        const pos = new vscode.Position(line, 0);
        await vscode.window.showTextDocument(vscode.Uri.file(file), { selection: new vscode.Range(pos, pos), viewColumn: vscode.ViewColumn.One });
    }

    /** Opens a response body in a read-only editor, in its language. */
    async openInEditor(node?: ResponseNode): Promise<void> {
        node ??= await this.atCursor();
        if (node?.type !== 'entry') {
            return;
        }
        const when = node.when ?? this.origin(node);
        await openResponseInEditor(responseDocs.add(`${path.basename(node.file)}:${node.entry.line} (${when})`, node.entry, false), hurlColumn());
    }

    /** Every response of the request `node` shows, newest first: session, history, then cache. Copies once. */
    private async responsesOf(node: Extract<ResponseNode, { type: 'entry' }>): Promise<Recorded[]> {
        const all: Recorded[] = [];
        for (const run of this.runs) {
            for (const f of run.files) {
                if (path.resolve(path.dirname(run.file), f.filename) === path.resolve(node.file)) {
                    const e = sameRequest(f.entries, node.entry);
                    if (e) {
                        all.push({ entry: e, when: `this session, ${run.finishedAt.toLocaleTimeString()}`, id: `s:${+run.finishedAt}`, origin: 'session', at: +run.finishedAt });
                    }
                }
            }
        }
        for (const h of await this.historyFiles()) {
            if (h.type !== 'historyFile' || path.resolve(h.source) !== path.resolve(node.file)) {
                continue;
            }
            for (const r of await this.getChildren(h)) {
                if (r.type === 'historyRun') {
                    const e = sameRequest(readRecordedRun(r.root, r.file), node.entry);
                    const at = historyStamp(r.file);
                    if (e) {
                        all.push({ entry: e, when: `${at?.toLocaleString() ?? path.basename(r.file)}${r.pinned ? ' (pinned)' : ''}`, id: `h:${r.file}`, origin: 'history', at: at && +at });
                    }
                }
            }
        }
        const cache = (await this.getChildren({ type: 'group', label: 'cache' })).find((c) => c.type === 'cacheFile' && path.resolve(c.source) === path.resolve(node.file));
        const cached = cache && sameRequest((await this.getChildren(cache)).flatMap((c) => (c.type === 'entry' ? [c.entry] : [])), node.entry);
        if (cached) {
            all.push({ entry: cached, when: 'last result (cache)', id: 'c', origin: 'cache' });
        }
        // Keep the one the person clicked, whichever origin it is from.
        const mine = all.find((x) => x.id === this.idOf(node));
        return distinct(mine ? [mine, ...all.filter((x) => x !== mine)] : all, (x) => signature(x.entry))
            .sort((a, b) => all.indexOf(a) - all.indexOf(b));
    }

    // ─── Command Palette: no tree item, so the target comes from the editor or a pick ───

    /** The response of the request under the cursor in the active .hurl editor: its newest recorded one. */
    private async atCursor(): Promise<Extract<ResponseNode, { type: 'entry' }> | undefined> {
        const ed = vscode.window.activeTextEditor;
        if (ed?.document.languageId !== 'hurl') {
            void vscode.window.showInformationMessage('Open a .hurl file and put the cursor on a request.');
            return undefined;
        }
        const cursor = ed.selection.active.line;
        const entries = parseEntries(ed.document.getText());
        const e = [...entries].reverse().find((x) => x.line <= cursor) ?? entries[0];
        if (!e) {
            void vscode.window.showInformationMessage('This file has no requests.');
            return undefined;
        }
        const file = ed.document.uri.fsPath;
        const stub = { type: 'entry' as const, file, entry: this.store.get(file, e.line + 1) ?? { line: e.line + 1, calls: [] as HurlEntryResult['calls'] } as HurlEntryResult, id: '' };
        const newest = (await this.responsesOf(stub))[0];
        if (!newest) {
            void vscode.window.showInformationMessage(`No response of ${e.method} ${e.url} yet: send it first.`);
            return undefined;
        }
        return { type: 'entry', file, entry: newest.entry, origin: newest.origin, when: newest.when, id: newest.id };
    }

    /** The active .hurl file, else one picked from those with recorded runs. */
    private async pickFile(): Promise<string | undefined> {
        const ed = vscode.window.activeTextEditor;
        if (ed?.document.languageId === 'hurl') {
            return ed.document.uri.fsPath;
        }
        const files = new Set<string>();
        for (const h of await this.historyFiles()) {
            if (h.type === 'historyFile') {
                files.add(h.source);
            }
        }
        const pick = await vscode.window.showQuickPick([...files].sort().map((f) => ({ label: path.basename(f), description: vscode.workspace.asRelativePath(path.dirname(f), false), f })), { title: 'Which .hurl file?' });
        return pick?.f;
    }

    /** A recorded run of a file, picked from its history. */
    private async pickRun(title: string, filter: (r: Extract<ResponseNode, { type: 'historyRun' }>) => boolean = () => true): Promise<ResponseNode | undefined> {
        const file = await this.pickFile();
        if (!file) {
            return undefined;
        }
        const runs: Extract<ResponseNode, { type: 'historyRun' }>[] = [];
        for (const h of await this.historyFiles()) {
            if (h.type === 'historyFile' && path.resolve(h.source) === path.resolve(file)) {
                for (const r of await this.getChildren(h)) {
                    if (r.type === 'historyRun' && filter(r)) {
                        runs.push(r);
                    }
                }
            }
        }
        if (!runs.length) {
            void vscode.window.showInformationMessage(`No recorded runs of ${path.basename(file)} for this.`);
            return undefined;
        }
        const pick = await vscode.window.showQuickPick(runs.map((r) => {
            const entries = readRecordedRun(r.root, r.file);
            const bad = entries.filter(failed).length;
            return { label: historyStamp(r.file)?.toLocaleString() ?? path.basename(r.file), description: `${entries.length} request${entries.length === 1 ? '' : 's'}${bad ? `, ${bad} failed` : ''}${r.pinned ? ' · pinned' : ''}`, r };
        }), { title: `${title}: ${path.basename(file)}` });
        return pick?.r;
    }

    /** A run for "Compare Runs...": the active file's newest one. */
    private async newestRunOfFile(): Promise<ResponseNode | undefined> {
        const file = await this.pickFile();
        if (!file) {
            return undefined;
        }
        for (const run of this.runs) {
            if (run.files.some((f) => path.resolve(path.dirname(run.file), f.filename) === path.resolve(file))) {
                return { type: 'run', run };
            }
        }
        for (const h of await this.historyFiles()) {
            if (h.type === 'historyFile' && path.resolve(h.source) === path.resolve(file)) {
                return (await this.getChildren(h))[0];
            }
        }
        void vscode.window.showInformationMessage(`${path.basename(file)} has no recorded runs yet.`);
        return undefined;
    }

    private async diff(name: string, older: { entry: HurlEntryResult; when: string }, newer: { entry: HurlEntryResult; when: string }): Promise<void> {
        await vscode.commands.executeCommand('vscode.diff',
            responseDocs.add(`${name} (${older.when})`, older.entry),
            responseDocs.add(`${name} (${newer.when})`, newer.entry),
            `${name}: ${older.when} ↔ ${newer.when}`,
            { viewColumn: hurlColumn(), preview: true });
    }

    /** Diffs a response with the one before it of the same request (session, history, else cache). */
    async compare(node?: ResponseNode): Promise<void> {
        node ??= await this.atCursor();
        if (node?.type !== 'entry') {
            return;
        }
        const all = await this.responsesOf(node);
        const i = all.findIndex((x) => x.id === this.idOf(node));
        const previous = all[i >= 0 ? i + 1 : 0];
        if (!previous) {
            void vscode.window.showInformationMessage('No earlier response of this request to compare with.');
            return;
        }
        await this.diff(`${path.basename(node.file)}:${node.entry.line}`, previous, { entry: node.entry, when: node.when ?? 'this response' });
    }

    /** Diffs a response with any other recorded response of the same request. */
    async compareWith(node?: ResponseNode): Promise<void> {
        node ??= await this.atCursor();
        if (node?.type !== 'entry') {
            return;
        }
        const all = await this.responsesOf(node); // The newest first.
        const others = all.filter((x) => x.id !== this.idOf(node));
        if (!others.length) {
            void vscode.window.showInformationMessage('No other response of this request to compare with.');
            return;
        }
        const pick = await vscode.window.showQuickPick(others.map((x) => {
            const res = x.entry.calls.at(-1)?.response;
            return { label: x.when, description: `${res ? `HTTP ${res.status}` : 'no response'} · ${x.entry.time} ms`, x };
        }), { title: `Compare ${path.basename(node.file)}:${node.entry.line} with…`, placeHolder: 'Pick a run of this request' });
        if (pick) {
            const mine = { entry: node.entry, when: node.when ?? 'this response' };
            const at = all.findIndex((x) => x.id === this.idOf(node));
            const pair = at >= 0 && all.indexOf(pick.x) < at ? [mine, pick.x] : [pick.x, mine];
            await this.diff(`${path.basename(node.file)}:${node.entry.line}`, pair[0], pair[1]);
        }
    }

    /** The runs of one .hurl file: this session's, history's and the cache's. */
    private async runsOf(file: string): Promise<RunChoice[]> {
        const out: RunChoice[] = [];
        for (const run of this.runs) {
            const f = run.files.find((x) => path.resolve(path.dirname(run.file), x.filename) === path.resolve(file));
            if (f) {
                out.push({ label: `This session, ${run.finishedAt.toLocaleTimeString()}`, description: runOutcome(f.entries), entries: f.entries, id: `s:${+run.finishedAt}`, origin: 'session', at: +run.finishedAt });
            }
        }
        for (const h of await this.historyFiles()) {
            if (h.type === 'historyFile' && path.resolve(h.source) === path.resolve(file)) {
                for (const r of await this.getChildren(h)) {
                    if (r.type === 'historyRun') {
                        const entries = readRecordedRun(r.root, r.file);
                        const at = historyStamp(r.file);
                        out.push({ label: at?.toLocaleString() ?? path.basename(r.file), description: `${runOutcome(entries)}${r.pinned ? ' · pinned' : ''}`, entries, id: `h:${r.file}`, origin: 'history', at: at && +at });
                    }
                }
            }
        }
        const cache = (await this.getChildren({ type: 'group', label: 'cache' })).find((c) => c.type === 'cacheFile' && path.resolve(c.source) === path.resolve(file));
        if (cache) {
            const entries = (await this.getChildren(cache)).flatMap((c) => (c.type === 'entry' ? [c.entry] : []));
            out.push({ label: 'Last results (cache)', description: runOutcome(entries), entries, id: 'c', origin: 'cache' });
        }
        return out;
    }

    /** Diffs a whole run of a file with another run of it. */
    async compareRuns(node?: ResponseNode): Promise<void> {
        node ??= await this.newestRunOfFile();
        if (!node) {
            return;
        }
        const file = this.sourceOf(node);
        if (!file || node.type === 'entry') {
            return;
        }
        const all = await this.runsOf(file);
        const mine = node.type === 'run'
            ? node.run.files.flatMap((f) => f.entries)
            : node.type === 'historyRun' ? readRecordedRun(node.root, node.file)
                : (await this.getChildren(node)).flatMap((c) => (c.type === 'entry' ? [c.entry] : []));
        const id = node.type === 'run' ? `s:${+node.run.finishedAt}` : node.type === 'historyRun' ? `h:${node.file}` : 'c';
        const self = all.find((r) => r.id === id);
        const sig = (r: RunChoice) => r.entries.map(signature).join('\n');
        const others = distinct(self ? [self, ...all.filter((r) => r !== self)] : all, sig).filter((r) => r !== self);
        if (!others.length) {
            void vscode.window.showInformationMessage(`No other run of ${path.basename(file)} to compare with.`);
            return;
        }
        const pick = await vscode.window.showQuickPick(others.map((r) => ({ label: r.label, description: r.description, r })), { title: `Compare this run of ${path.basename(file)} with…` });
        if (!pick) {
            return;
        }
        const thisLabel = self?.label ?? 'this run';
        const pair = [{ label: pick.r.label, entries: pick.r.entries }, { label: thisLabel, entries: mine }];
        if (self?.at !== undefined && pick.r.at !== undefined && pick.r.at > self.at) {
            pair.reverse(); // The older one is on the left.
        }
        await vscode.commands.executeCommand('vscode.diff',
            responseDocs.put(`${path.basename(file)} (${pair[0].label})`, runForDiff(pair[0].entries)),
            responseDocs.put(`${path.basename(file)} (${pair[1].label})`, runForDiff(pair[1].entries)),
            `${path.basename(file)}: ${pair[0].label} ↔ ${pair[1].label}`,
            { viewColumn: hurlColumn(), preview: true });
    }

    /** Opens the trace of a recorded run: every step, hook, variable, cookie and error, in order. */
    /**
     * Shows a run's log: every step it took, with what was written and what scripts and
     * settings put in. Without a node: of the last result of the request at the cursor, or
     * of a recorded run.
     */
    async openLog(node?: ResponseNode): Promise<void> {
        let entries: HurlEntryResult[] = [];
        let file: string | undefined;
        const ed = vscode.window.activeTextEditor;
        if (!node && ed?.document.languageId === 'hurl') {
            file = ed.document.uri.fsPath;
            const at = parseEntries(ed.document.getText()).map((e) => e.line + 1);
            const cursor = ed.selection.active.line + 1;
            // The request at the cursor first, then those before it, then those after.
            const near = [...at.filter((l) => l <= cursor).reverse(), ...at.filter((l) => l > cursor)];
            entries = near.map((l) => this.store.get(ed.document.uri.fsPath, l)).filter((e): e is HurlEntryResult => !!e);
        }
        if (!entries.length) {
            node ??= await this.pickRun('Show the log of a run', (r) => fs.existsSync(runLogPath(r.file)));
            if (!node) {
                return;
            }
            file = this.sourceOf(node);
            entries = node.type === 'entry' ? [node.entry]
                : node.type === 'historyRun' ? readRecordedRun(node.root, node.file)
                    : node.type === 'run' ? node.run.files.flatMap((f) => f.entries) : [];
        }
        const entry = entries.find((e) => runLogOf(e) && entryFailed(e)) ?? entries.find((e) => runLogOf(e)) ?? entries[0];
        if (!file || !entry) {
            void vscode.window.showInformationMessage('This run has no log: it sent nothing, or was recorded by an older hurl-tools.');
            return;
        }
        ResponsePanel.show({ file, line: entry.line, result: entry }, false, 'log');
    }

    async openTrace(node?: ResponseNode): Promise<void> {
        node ??= await this.pickRun('Open the trace of a run', (r) => fs.existsSync(runTracePath(r.file)));
        if (node?.type !== 'historyRun') {
            return;
        }
        const trace = runTracePath(node.file);
        if (!fs.existsSync(trace)) {
            void vscode.window.showInformationMessage('This run has no trace: it was recorded by an older hurl-tools.');
            return;
        }
        const doc = await vscode.workspace.openTextDocument(vscode.Uri.file(trace));
        await vscode.window.showTextDocument(doc, { preview: true, viewColumn: hurlColumn() });
    }

    async pin(node?: ResponseNode, pinned = true): Promise<void> {
        node ??= await this.pickRun(pinned ? 'Pin a run' : 'Unpin a run', (r) => r.pinned !== pinned);
        if (node?.type !== 'historyRun') {
            return;
        }
        const rel = historyRel(node.root, node.file);
        const pins = readPins(node.root).filter((p) => p !== rel);
        await writePins(node.root, pinned ? [...pins, rel] : pins);
        this.changed.fire();
    }

    /** Deletes a cached result file, a history run, or a file's whole history. */
    async delete(node?: ResponseNode): Promise<void> {
        node ??= await this.pickRun('Delete a run');
        if (node?.type !== 'cacheFile' && node?.type !== 'historyRun' && node?.type !== 'historyFile') {
            return;
        }
        const name = path.basename(node.source);
        const what = node.type === 'cacheFile' ? `the cached last results of ${name}`
            : node.type === 'historyFile' ? `every recorded run of ${name}, pinned ones too`
                : `the run of ${name} from ${historyStamp(node.file)?.toLocaleString() ?? path.basename(node.file)}`;
        const ok = await vscode.window.showWarningMessage(`Delete ${what}?`, { modal: true }, 'Delete');
        if (ok !== 'Delete') {
            return;
        }
        if (node.type === 'cacheFile') {
            await vscode.workspace.fs.delete(vscode.Uri.file(node.file));
        } else {
            const target = node.type === 'historyRun' ? node.file : path.join(node.root, '.hurl', 'history', node.dir);
            const rel = historyRel(node.root, target);
            await vscode.workspace.fs.delete(vscode.Uri.file(target), { recursive: true });
            if (node.type === 'historyRun') {
                fs.rmSync(runTracePath(node.file), { force: true });
                fs.rmSync(runLogPath(node.file), { force: true });
            }
            const pins = readPins(node.root);
            const left = pins.filter((p) => p !== rel && !p.startsWith(`${rel}/`));
            if (left.length !== pins.length) {
                await writePins(node.root, left);
            }
            this.collectBodies(node.root);
        }
        this.changed.fire();
    }

    /** Deletes stored bodies that no run uses any more. */
    private collectBodies(root: string): void {
        const base = path.join(root, '.hurl', 'history');
        const used = new Set<string>();
        const walk = (dir: string) => {
            for (const d of fs.readdirSync(dir, { withFileTypes: true })) {
                const p = path.join(dir, d.name);
                if (d.isDirectory() && p !== path.join(base, 'bodies')) {
                    walk(p);
                    if (!fs.readdirSync(p).length) {
                        fs.rmdirSync(p);
                    }
                } else if (d.isFile() && dir !== base && /\.(json|log\.jsonl)$/.test(d.name)) {
                    for (const m of readText(p).matchAll(/"body_ref":\s*"([0-9a-f]+)"/g)) {
                        used.add(m[1]);
                    }
                }
            }
        };
        try {
            walk(base);
            const bodies = path.join(base, 'bodies');
            for (const n of fs.existsSync(bodies) ? fs.readdirSync(bodies) : []) {
                if (!used.has(n.replace(/\.json$/, ''))) {
                    fs.rmSync(path.join(bodies, n), { force: true });
                }
            }
        } catch {
            // Best effort: the runner prunes too.
        }
    }

    clearSession(): void {
        this.runs.length = 0;
        this.changed.fire();
    }

    async clearCache(): Promise<void> {
        const ok = await vscode.window.showWarningMessage('Delete the cached last results (.hurl/cache/) of every project?', { modal: true }, 'Delete');
        if (ok !== 'Delete') {
            return;
        }
        const files = await vscode.workspace.findFiles('**/.hurl/cache/**/*.hurl.json', '**/node_modules/**');
        await Promise.all(files.map((f) => vscode.workspace.fs.delete(f)));
        this.changed.fire();
    }

    /** Deletes the run history of every project; pinned runs stay unless asked. */
    async clearHistory(): Promise<void> {
        const ok = await vscode.window.showWarningMessage('Delete the run history (.hurl/history/) of every project?', { modal: true, detail: 'Pinned runs are kept unless you delete them too.' }, 'Delete', 'Delete Pinned Too');
        if (!ok) {
            return;
        }
        const roots = new Set<string>();
        for (const h of await this.historyFiles()) {
            if (h.type === 'historyFile') {
                roots.add(h.root);
            }
        }
        for (const root of roots) {
            if (ok === 'Delete Pinned Too') {
                await vscode.workspace.fs.delete(vscode.Uri.file(path.join(root, '.hurl', 'history')), { recursive: true });
                continue;
            }
            const pins = new Set(readPins(root));
            for (const h of await this.historyFiles()) {
                if (h.type !== 'historyFile' || h.root !== root) {
                    continue;
                }
                for (const r of await this.getChildren(h)) {
                    if (r.type === 'historyRun' && !pins.has(historyRel(root, r.file))) {
                        fs.rmSync(r.file, { force: true });
                    }
                }
            }
            this.collectBodies(root);
        }
        this.changed.fire();
    }

    dispose(): void {
        this.subs.forEach((s) => s.dispose());
        this.changed.dispose();
    }
}
