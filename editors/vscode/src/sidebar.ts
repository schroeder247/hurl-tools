import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { findHurlFiles } from './discovery';
import { parseEntries } from './model';
import { hookTemplate, isValidSecretName, parseDotenv, readSettings } from './project';
import {
    addProfile, attachHook, removeDotenv, removeProfile, removeSettingsVariable, renameDotenv, renameProfile,
    renameSettingsVariable, requireSecret, setDotenv, unrequireSecret, setSettingsVariable, settingsVariables, typedValue
} from './projectEdit';
import { ProfilePicker } from './profiles';
import { hurlColumn, ResponsePanel } from './response';
import { HurlEntryResult, projectRoot, ResultStore, RunResult } from './run';
import { ProjectSecrets } from './secrets';

/** Every Hurl project (folder with a `.hurl/` directory) in the workspace. */
export async function findProjects(): Promise<string[]> {
    const roots = new Set<string>();
    for (const u of await vscode.workspace.findFiles('**/.hurl/**', '**/node_modules/**', 2000)) {
        const parts = u.fsPath.split(path.sep);
        const i = parts.lastIndexOf('.hurl');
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

function projectItem(root: string): vscode.TreeItem {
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

/** Writes through VS Code, so open editors update and the change can be undone there. */
export async function writeText(file: string, text: string): Promise<void> {
    await fs.promises.mkdir(path.dirname(file), { recursive: true });
    const uri = vscode.Uri.file(file);
    const open = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === uri.fsPath);
    if (open) {
        const edit = new vscode.WorkspaceEdit();
        edit.replace(uri, new vscode.Range(0, 0, open.lineCount, 0), text);
        await vscode.workspace.applyEdit(edit);
        await open.save();
    } else {
        await vscode.workspace.fs.writeFile(uri, Buffer.from(text, 'utf8'));
    }
}

const NAME = /^[A-Za-z_][A-Za-z0-9_-]*$/;
const askName = (title: string, value = '') =>
    vscode.window.showInputBox({ title, value, prompt: 'Used as {{name}} in .hurl files', validateInput: (v) => (NAME.test(v) ? undefined : 'Use letters, digits, - and _, not starting with a digit') });

// ─── Variables & Profiles ────────────────────────────────────────────────────────────

/** Where a variable lives. Files stay the source of truth; the view only edits them. */
type Layer =
    | { kind: 'settings'; root: string; profile?: string }
    | { kind: 'env'; root: string; file: string }
    | { kind: 'secrets'; root: string }
    | { kind: 'cache'; root: string };

type VarNode =
    | { type: 'project'; root: string }
    | { type: 'profiles'; root: string }
    | { type: 'profile'; root: string; name: string }
    | { type: 'layer'; layer: Layer }
    | { type: 'var'; layer: Layer; name: string; value: string }
    | { type: 'empty'; layer: Layer };

function settingsFile(root: string): string {
    return path.join(root, '.hurl', 'settings.json');
}

function envFiles(root: string): string[] {
    try {
        return fs.readdirSync(path.join(root, '.hurl')).filter((f) => /^\.env(\..+)?$/.test(f) && f !== '.env.cache').sort();
    } catch {
        return [];
    }
}

export class VariablesView implements vscode.TreeDataProvider<VarNode>, vscode.Disposable {
    private readonly changed = new vscode.EventEmitter<void>();
    readonly onDidChangeTreeData = this.changed.event;
    private readonly subs: vscode.Disposable[];

    constructor(private readonly secrets: ProjectSecrets, private readonly profiles: ProfilePicker, store: ResultStore) {
        const watcher = vscode.workspace.createFileSystemWatcher('**/.hurl/{settings.json,.env*}');
        const refresh = () => this.changed.fire();
        this.subs = [
            watcher, watcher.onDidChange(refresh), watcher.onDidCreate(refresh), watcher.onDidDelete(refresh),
            secrets.onDidChange(refresh), profiles.onDidChange(refresh), store.onDidRecord(refresh)
        ];
    }

    refresh(): void {
        this.changed.fire();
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
        if (node.type === 'layer') {
            const vars = await this.variables(node.layer);
            // An empty layer says how to fill it instead of looking broken.
            return vars.length || node.layer.kind === 'cache' ? vars : [{ type: 'empty', layer: node.layer }];
        }
        return [];
    }

    private projectChildren(root: string): VarNode[] {
        const layers: VarNode[] = [
            { type: 'profiles', root },
            { type: 'layer', layer: { kind: 'settings', root } },
            ...readSettings(root).profiles.map((p): VarNode => ({ type: 'layer', layer: { kind: 'settings', root, profile: p } })),
            ...(envFiles(root).length ? envFiles(root) : ['.env']).map((f): VarNode => ({ type: 'layer', layer: { kind: 'env', root, file: f } })),
            { type: 'layer', layer: { kind: 'secrets', root } }
        ];
        if (fs.existsSync(path.join(root, '.hurl', '.env.cache'))) {
            layers.push({ type: 'layer', layer: { kind: 'cache', root } });
        }
        return layers;
    }

    private async variables(layer: Layer): Promise<VarNode[]> {
        const show = (v: unknown) => (typeof v === 'string' ? v : JSON.stringify(v));
        switch (layer.kind) {
            case 'settings':
                return Object.entries(settingsVariables(readText(settingsFile(layer.root)), { profile: layer.profile }))
                    .map(([name, v]) => ({ type: 'var', layer, name, value: show(v) }));
            case 'env':
                return Object.entries(parseDotenv(readText(path.join(layer.root, '.hurl', layer.file))))
                    .map(([name, value]) => ({ type: 'var', layer, name, value }));
            case 'cache':
                return Object.entries(parseDotenv(readText(path.join(layer.root, '.hurl', '.env.cache'))))
                    .map(([name, value]) => ({ type: 'var', layer, name, value }));
            case 'secrets': {
                const stored = await this.secrets.all(layer.root);
                const names = [...new Set([...readSettings(layer.root).requiredSecrets, ...Object.keys(stored)])];
                return names.map((name) => ({ type: 'var', layer, name, value: name in stored ? 'set' : 'missing' }));
            }
        }
    }

    getTreeItem(node: VarNode): vscode.TreeItem {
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
                const labels: Record<Layer['kind'], [string, string, string]> = {
                    settings: [l.kind === 'settings' && l.profile ? `Profile "${l.profile}"` : 'Shared variables', 'settings.json', 'symbol-variable'],
                    env: [l.kind === 'env' ? l.file : '.env', l.kind === 'env' && /local/.test(l.file) ? 'only on this machine' : 'environment file', 'file'],
                    secrets: ['Secrets', 'OS keychain', 'key'],
                    cache: ['Captured values', '.env.cache, from the last runs', 'history']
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
            case 'var': {
                const item = new vscode.TreeItem(node.name);
                const secret = node.layer.kind === 'secrets';
                item.description = node.value;
                item.iconPath = new vscode.ThemeIcon(secret ? (node.value === 'set' ? 'lock' : 'warning') : 'symbol-variable');
                item.tooltip = new vscode.MarkdownString(`\`{{${node.name}}}\`${secret ? '' : ` = \`${node.value}\``}`);
                item.contextValue = `hurlVar.${node.layer.kind}`;
                if (node.layer.kind !== 'cache') {
                    item.command = { command: 'hurl.var.edit', title: 'Edit Value', arguments: [node] };
                }
                return item;
            }
        }
    }

    // Commands. Each reads the file, changes one thing and writes it back.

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
        const value = await vscode.window.showInputBox({ title: `Value of ${name}`, prompt: layer.kind === 'settings' ? 'Numbers and true/false are stored as such' : undefined });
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
        const to = await askName(`Rename ${node.name}`, node.name);
        if (!to || to === node.name) {
            return;
        }
        const l = node.layer;
        if (l.kind === 'settings') {
            await writeText(settingsFile(l.root), renameSettingsVariable(readText(settingsFile(l.root)), { profile: l.profile }, node.name, to));
        } else {
            const file = path.join(l.root, '.hurl', l.file);
            await writeText(file, renameDotenv(readText(file), node.name, to));
        }
        const uses = await vscode.workspace.findFiles(new vscode.RelativePattern(l.root, '**/*.hurl'), '**/node_modules/**');
        void vscode.window.showInformationMessage(
            `Renamed ${node.name} to ${to}. Requests still using {{${node.name}}} need updating.`, 'Find Uses'
        ).then((pick) => pick && vscode.commands.executeCommand('workbench.action.findInFiles', { query: `{{${node.name}}}`, filesToInclude: uses.length ? vscode.workspace.asRelativePath(l.root) : undefined }));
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
                    await writeText(settingsFile(l.root), unrequireSecret(readText(settingsFile(l.root)), node.name));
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
            await writeText(settingsFile(l.root), removeSettingsVariable(readText(settingsFile(l.root)), { profile: l.profile }, node.name));
        } else if (l.kind === 'env' || l.kind === 'cache') {
            const file = path.join(l.root, '.hurl', l.kind === 'env' ? l.file : '.env.cache');
            await writeText(file, removeDotenv(readText(file), node.name));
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
        const file = l.kind === 'settings' ? settingsFile(l.root) : path.join(l.root, '.hurl', l.kind === 'env' ? l.file : '.env.cache');
        if (!fs.existsSync(file)) {
            await writeText(file, l.kind === 'settings' ? '{\n}\n' : '');
        }
        const doc = await vscode.workspace.openTextDocument(file);
        const line = node.type === 'var' ? doc.getText().split('\n').findIndex((t) => t.includes(node.name)) : -1;
        const pos = new vscode.Position(Math.max(line, 0), 0);
        await vscode.window.showTextDocument(doc, { selection: new vscode.Range(pos, pos) });
    }

    async clearCache(node: VarNode): Promise<void> {
        const root = node.type === 'layer' ? node.layer.root : undefined;
        if (root) {
            await fs.promises.rm(path.join(root, '.hurl', '.env.cache'), { force: true });
            this.refresh();
        }
    }

    async addProfile(node?: VarNode): Promise<void> {
        const root = node && 'root' in node ? node.root : node?.type === 'layer' ? node.layer.root : (await findProjects())[0];
        if (!root) {
            return;
        }
        const name = await askName('New profile');
        if (name) {
            await writeText(settingsFile(root), addProfile(readText(settingsFile(root)), name));
            this.refresh();
        }
    }

    async renameProfile(node: VarNode): Promise<void> {
        if (node.type !== 'profile') {
            return;
        }
        const to = await askName(`Rename profile ${node.name}`, node.name);
        if (to && to !== node.name) {
            await writeText(settingsFile(node.root), renameProfile(readText(settingsFile(node.root)), node.name, to));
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
            await writeText(settingsFile(node.root), removeProfile(readText(settingsFile(node.root)), node.name));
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
        const root = (await findProjects())[0];
        if (!root) {
            void vscode.window.showInformationMessage('Create a Hurl project first.');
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
            await writeText(settingsFile(layer.root), setSettingsVariable(readText(settingsFile(layer.root)), { profile: layer.profile }, name, typedValue(value)));
        } else if (layer.kind === 'env') {
            const file = path.join(layer.root, '.hurl', layer.file);
            await writeText(file, setDotenv(readText(file), name, value));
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
        await writeText(settingsFile(root), requireSecret(readText(settingsFile(root)), name));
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
        this.subs = [watcher, watcher.onDidCreate(refresh), watcher.onDidDelete(refresh), watcher.onDidChange(refresh)];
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
        const root = node && 'root' in node ? node.root : (await findProjects())[0];
        if (!root) {
            void vscode.window.showInformationMessage('Create a Hurl project first.');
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
            for (const e of parseEntries(readText(u.fsPath))) {
                picks.push({ label: `${e.method} ${e.url}`, description: `${vscode.workspace.asRelativePath(u, false)}:${e.line + 1}`, file: u.fsPath, line: e.line });
            }
        }
        const target = await vscode.window.showQuickPick(picks, { title: `Run ${name} for which request?`, matchOnDescription: true });
        if (!target) {
            return;
        }
        const phase = /^export\s+(async\s+)?function\s+after\b/m.test(readText(node.file)) && !/^export\s+(async\s+)?function\s+before\b/m.test(readText(node.file)) ? 'after' : 'before';
        await writeText(target.file, attachHook(readText(target.file), target.line, phase, name));
        const pos = new vscode.Position(target.line, 0);
        await vscode.window.showTextDocument(vscode.Uri.file(target.file), { selection: new vscode.Range(pos, pos) });
        this.refresh();
    }

    async remove(node: ScriptNode): Promise<void> {
        if (node.type !== 'script') {
            return;
        }
        const uses = (await this.getChildren(node)).length;
        const ok = await vscode.window.showWarningMessage(
            `Delete ${path.basename(node.file)}?${uses ? ` ${uses} request${uses === 1 ? '' : 's'} still use${uses === 1 ? 's' : ''} it.` : ''}`, { modal: true }, 'Delete');
        if (ok === 'Delete') {
            await vscode.workspace.fs.delete(vscode.Uri.file(node.file), { useTrash: true });
            this.refresh();
        }
    }

    dispose(): void {
        this.subs.forEach((s) => s.dispose());
        this.changed.dispose();
    }
}

// ─── Responses: this session's runs and each project's cached last results ───────────

interface CacheEntry {
    index: number;
    line: number;
    request: string;
    success: boolean;
    status?: number | null;
    time_ms: number;
    asserts: { line: number; success: boolean; message?: string }[];
    captures: { name: string; value: string }[];
    response?: { content_type?: string; headers?: { name: string; value: string }[]; body?: unknown };
}

type ResponseNode =
    | { type: 'group'; label: 'session' | 'cache' }
    | { type: 'run'; run: RunResult }
    | { type: 'cacheFile'; file: string; source: string }
    | { type: 'entry'; file: string; entry: HurlEntryResult; run?: RunResult };

function fromCache(e: CacheEntry): HurlEntryResult {
    const [method, ...url] = e.request.split(' ');
    const body = e.response?.body;
    return {
        index: e.index,
        line: e.line,
        calls: e.status == null ? [] : [{
            request: { method, url: url.join(' '), headers: [] },
            response: {
                http_version: '',
                status: e.status,
                headers: e.response?.headers ?? [],
                bodyText: body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body)
            },
            timings: {}
        }],
        captures: e.captures,
        asserts: e.asserts,
        time: e.time_ms,
        curl_cmd: ''
    };
}

function failed(e: HurlEntryResult): boolean {
    return e.calls.length === 0 || e.asserts.some((a) => !a.success);
}

/** Response bodies for the diff editor, by id. */
class ResponseDocs implements vscode.TextDocumentContentProvider {
    static readonly scheme = 'hurl-response';
    private readonly docs = new Map<string, string>();
    private next = 0;

    add(title: string, entry: HurlEntryResult): vscode.Uri {
        const res = entry.calls.at(-1)?.response;
        let body = res?.bodyText ?? '';
        try {
            body = JSON.stringify(JSON.parse(body), null, 2);
        } catch {
            // Not JSON.
        }
        // The cache keeps no HTTP version, so the status line leaves it out on both sides.
        const head = res ? [`HTTP ${res.status}`, ...res.headers.map((h) => `${h.name}: ${h.value}`), ''] : ['(no response)', ''];
        const id = String(this.next++);
        this.docs.set(id, [...head, body].join('\n'));
        return vscode.Uri.from({ scheme: ResponseDocs.scheme, path: `/${title}`, query: id });
    }

    provideTextDocumentContent(uri: vscode.Uri): string {
        return this.docs.get(uri.query) ?? '';
    }
}

export class ResponsesView implements vscode.TreeDataProvider<ResponseNode>, vscode.Disposable {
    static readonly HISTORY = 50;
    private readonly changed = new vscode.EventEmitter<void>();
    readonly onDidChangeTreeData = this.changed.event;
    private readonly runs: RunResult[] = [];
    private readonly subs: vscode.Disposable[];
    readonly docs = new ResponseDocs();

    constructor(store: ResultStore) {
        const watcher = vscode.workspace.createFileSystemWatcher('**/.hurl/cache/**/*.hurl.json');
        const refresh = () => this.changed.fire();
        this.subs = [
            store.onDidRecord((r) => {
                this.runs.unshift(r);
                this.runs.length = Math.min(this.runs.length, ResponsesView.HISTORY);
                refresh();
            }),
            watcher, watcher.onDidChange(refresh), watcher.onDidCreate(refresh), watcher.onDidDelete(refresh),
            vscode.workspace.registerTextDocumentContentProvider(ResponseDocs.scheme, this.docs)
        ];
    }

    async getChildren(node?: ResponseNode): Promise<ResponseNode[]> {
        if (!node) {
            return [{ type: 'group', label: 'session' }, { type: 'group', label: 'cache' }];
        }
        if (node.type === 'group' && node.label === 'session') {
            return this.runs.map((run) => ({ type: 'run', run }));
        }
        if (node.type === 'group') {
            const files = await vscode.workspace.findFiles('**/.hurl/cache/**/*.hurl.json', '**/node_modules/**', 500);
            return files.map((u) => {
                const rel = u.fsPath.split(`${path.sep}.hurl${path.sep}cache${path.sep}`);
                const source = path.join(rel[0], rel[1]?.replace(/\.json$/, '') ?? '');
                return { type: 'cacheFile' as const, file: u.fsPath, source };
            }).sort((a, b) => a.source.localeCompare(b.source));
        }
        if (node.type === 'run') {
            return node.run.files.flatMap((f) => f.entries.map((entry) => ({ type: 'entry' as const, file: path.resolve(path.dirname(node.run.file), f.filename), entry, run: node.run })));
        }
        if (node.type === 'cacheFile') {
            try {
                const doc = JSON.parse(readText(node.file)) as { entries?: CacheEntry[] };
                return (doc.entries ?? []).map((e) => ({ type: 'entry', file: node.source, entry: fromCache(e) }));
            } catch {
                return [];
            }
        }
        return [];
    }

    getTreeItem(node: ResponseNode): vscode.TreeItem {
        if (node.type === 'group') {
            const session = node.label === 'session';
            const item = new vscode.TreeItem(session ? 'This session' : 'Last results (cache)', vscode.TreeItemCollapsibleState.Expanded);
            item.description = session ? `${this.runs.length} run${this.runs.length === 1 ? '' : 's'}` : '.hurl/cache/';
            item.iconPath = new vscode.ThemeIcon(session ? 'history' : 'database');
            item.contextValue = session ? 'hurlHistory' : 'hurlCache';
            return item;
        }
        if (node.type === 'run') {
            const entries = node.run.files.flatMap((f) => f.entries);
            const bad = entries.filter(failed).length;
            const item = new vscode.TreeItem(path.basename(node.run.file), entries.length ? vscode.TreeItemCollapsibleState.Collapsed : vscode.TreeItemCollapsibleState.None);
            item.description = `${entries.length ? `${entries.length} request${entries.length === 1 ? '' : 's'}${bad ? `, ${bad} failed` : ''}` : 'did not run'} · ${node.run.finishedAt.toLocaleTimeString()}`;
            item.iconPath = new vscode.ThemeIcon(entries.length && !bad ? 'pass' : 'error', new vscode.ThemeColor(entries.length && !bad ? 'testing.iconPassed' : 'testing.iconFailed'));
            item.tooltip = node.run.stderr.trim() || node.run.file;
            item.contextValue = 'hurlRun';
            if (!entries.length) {
                item.command = { command: 'hurl.showLog', title: 'Show Log' };
            }
            return item;
        }
        if (node.type === 'cacheFile') {
            const item = new vscode.TreeItem(path.basename(node.source), vscode.TreeItemCollapsibleState.Collapsed);
            const dir = vscode.workspace.asRelativePath(path.dirname(node.source), false);
            item.description = dir && dir !== path.dirname(node.source) ? dir : undefined;
            item.resourceUri = vscode.Uri.file(node.source);
            item.iconPath = vscode.ThemeIcon.File;
            item.contextValue = 'hurlCacheFile';
            return item;
        }
        const call = node.entry.calls.at(-1);
        const label = call ? `${call.response.status} ${call.request.method} ${call.request.url}` : `line ${node.entry.line}: no response`;
        const item = new vscode.TreeItem(label);
        item.description = `${node.entry.time} ms`;
        item.iconPath = new vscode.ThemeIcon(failed(node.entry) ? 'error' : 'pass', new vscode.ThemeColor(failed(node.entry) ? 'testing.iconFailed' : 'testing.iconPassed'));
        item.tooltip = `${path.basename(node.file)}, line ${node.entry.line}`;
        item.contextValue = node.run ? 'hurlResponse.session' : 'hurlResponse.cache';
        item.command = { command: 'hurl.responses.openResponse', title: 'Open Response', arguments: [node] };
        return item;
    }

    open(node: ResponseNode): void {
        if (node?.type === 'entry') {
            ResponsePanel.show({ file: node.file, line: node.entry.line, result: node.entry }, false);
        }
    }

    /** Diffs a response with the previous one of the same request (session, else cache). */
    async compare(node: ResponseNode): Promise<void> {
        if (node?.type !== 'entry') {
            return;
        }
        const same = (f: string, e: HurlEntryResult) => path.resolve(f) === path.resolve(node.file) && e.line === node.entry.line;
        const all: { entry: HurlEntryResult; when: string }[] = [];
        for (const run of this.runs) {
            for (const f of run.files) {
                for (const e of f.entries) {
                    if (same(path.resolve(path.dirname(run.file), f.filename), e)) {
                        all.push({ entry: e, when: run.finishedAt.toLocaleTimeString() });
                    }
                }
            }
        }
        const i = all.findIndex((x) => x.entry === node.entry);
        let previous = i >= 0 ? all[i + 1] : undefined;
        if (!previous) {
            const cache = (await this.getChildren({ type: 'group', label: 'cache' })).find((c) => c.type === 'cacheFile' && path.resolve(c.source) === path.resolve(node.file));
            const cached = cache ? (await this.getChildren(cache)).find((c) => c.type === 'entry' && c.entry.line === node.entry.line) : undefined;
            if (cached?.type === 'entry' && cached.entry !== node.entry) {
                previous = { entry: cached.entry, when: 'cache' };
            }
        }
        if (!previous) {
            void vscode.window.showInformationMessage('No earlier response of this request to compare with.');
            return;
        }
        const name = `${path.basename(node.file)}:${node.entry.line}`;
        await vscode.commands.executeCommand('vscode.diff',
            this.docs.add(`${name} (${previous.when})`, previous.entry),
            this.docs.add(`${name} (latest)`, node.entry),
            `${name}: previous ↔ this response`,
            { viewColumn: hurlColumn(), preview: true });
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

    dispose(): void {
        this.subs.forEach((s) => s.dispose());
        this.changed.dispose();
    }
}
