import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { entryAtLine, parseEntries } from './model';
import { collectSteps, hookScriptBase, inheritedLevels, hookTemplate, hookTypeComment, isOldJsconfig, JSCONFIG, parseDotenv, projectTypes, readSettings, untypedHooks } from './project';
import { projectRoot } from './run';
import { readSettingsJson } from './projectEdit';

/**
 * Variables a hook can read: env files, settings (base and every profile) and cached
 * captures, from the workspace level down to this project's, the nearest winning.
 */
export function collectVariables(root: string): Record<string, unknown> {
    return Object.assign(collectWorkspaceVariables(root), levelVariables(root));
}

/** What a project inherits from the levels above it, the nearest winning (`workspace.variables`). */
export function collectWorkspaceVariables(root: string): Record<string, unknown> {
    const vars: Record<string, unknown> = {};
    for (const level of inheritedLevels(root)) {
        Object.assign(vars, levelVariables(level));
    }
    return vars;
}

/** The variables of one level's `.hurl/`. */
function levelVariables(root: string): Record<string, unknown> {
    const dir = path.join(root, '.hurl');
    const vars: Record<string, unknown> = {};
    let files: string[];
    try {
        files = fs.readdirSync(dir).filter((f) => f.startsWith('.env')).sort();
    } catch {
        return vars;
    }
    for (const f of files) {
        try {
            Object.assign(vars, parseDotenv(fs.readFileSync(path.join(dir, f), 'utf8')));
        } catch {
            // Unreadable: skip.
        }
    }
    try {
        const settings = readSettingsJson(fs.readFileSync(path.join(dir, 'settings.json'), 'utf8')) as {
            variables?: { inline?: Record<string, unknown> };
            profiles?: Record<string, { variables?: Record<string, unknown> }>;
        };
        Object.assign(vars, settings.variables?.inline ?? {});
        for (const p of Object.values(settings.profiles ?? {})) {
            Object.assign(vars, p.variables ?? {});
        }
    } catch {
        // No or invalid settings.
    }
    return vars;
}

function writeIfChanged(file: string, content: string): void {
    try {
        if (fs.readFileSync(file, 'utf8') === content) {
            return;
        }
    } catch {
        // Missing: write it.
    }
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, content);
}

/** What a new project's `.hurl/.gitignore` starts with, besides types/ (as `hurl-tools init` writes it). */
const PER_USER_FILES = '# Per-user Hurl files (auto-generated or local overrides)\ncache/\nhistory/\n.env.cache*\n.env.local\n.env.*.local\n';

/** Makes sure `.hurl/.gitignore` ignores generated types; a new one also covers what runs write. */
function ignoreTypes(root: string): void {
    const ignore = path.join(root, '.hurl', '.gitignore');
    let text = PER_USER_FILES;
    try {
        text = fs.readFileSync(ignore, 'utf8');
    } catch {
        // Created below.
    }
    if (!/^types\/?$/m.test(text)) {
        fs.writeFileSync(ignore, `${text}${text && !text.endsWith('\n') ? '\n' : ''}# Generated script types\ntypes/\n`);
    }
}

/**
 * Script IntelliSense: VS Code's own JavaScript service reads `.hurl/jsconfig.json` and the
 * generated `.hurl/types/*.d.ts`, so hooks get completion, hover and type checking.
 */
export class ScriptTypes implements vscode.Disposable {
    private readonly subs: vscode.Disposable[] = [];

    private readonly hints = vscode.languages.createDiagnosticCollection('hurl-scripts');

    constructor(private readonly extensionPath: string) {
        const scripts: vscode.DocumentSelector = { language: 'javascript', scheme: 'file', pattern: '**/.hurl/scripts/**/*.js' };
        this.subs.push(
            this.hints,
            vscode.commands.registerCommand('hurl.addHook', (uri?: vscode.Uri, line1?: number) => this.addHook(uri, line1)),
            vscode.languages.registerCodeActionsProvider(scripts, {
                provideCodeActions: (doc, range) => this.typeActions(doc, range)
            }, { providedCodeActionKinds: [vscode.CodeActionKind.QuickFix] }),
            vscode.workspace.onDidOpenTextDocument((d) => this.lint(d)),
            vscode.workspace.onDidChangeTextDocument((e) => this.lint(e.document)),
            vscode.workspace.onDidCloseTextDocument((d) => this.hints.delete(d.uri))
        );
        // Variables and secrets come from these files: keep `project.variables.*` current.
        const config = vscode.workspace.createFileSystemWatcher('**/.hurl/{.env*,settings.json}');
        const changed = (u: vscode.Uri) => this.refresh(path.dirname(path.dirname(u.fsPath)));
        this.subs.push(config, config.onDidCreate(changed), config.onDidChange(changed), config.onDidDelete(changed));
        vscode.workspace.textDocuments.forEach((d) => this.lint(d));
        void this.refreshAll();
    }

    private isScript(doc: vscode.TextDocument): boolean {
        return doc.uri.scheme === 'file' && doc.uri.fsPath.endsWith('.js') && /[\\/]\.hurl[\\/]scripts[\\/]/.test(doc.uri.fsPath);
    }

    /** A hint on hook exports without types: `steps`, `vars` and friends are `any` there. */
    private lint(doc: vscode.TextDocument): void {
        if (!this.isScript(doc)) {
            return;
        }
        this.hints.set(doc.uri, untypedHooks(doc.getText()).map((h) => {
            const line = doc.lineAt(h.line);
            const d = new vscode.Diagnostic(line.range, `Add Hurl types so ${h.phase}()'s context (steps, vars, ${h.phase === 'after' ? 'response, ' : ''}secrets) completes`, vscode.DiagnosticSeverity.Information);
            d.source = 'hurl';
            d.code = 'untyped-hook';
            return d;
        }));
    }

    private typeActions(doc: vscode.TextDocument, range: vscode.Range): vscode.CodeAction[] {
        return untypedHooks(doc.getText())
            .filter((h) => h.line >= range.start.line - 1 && h.line <= range.end.line + 1)
            .map((h) => {
                const action = new vscode.CodeAction('Add Hurl types', vscode.CodeActionKind.QuickFix);
                action.edit = new vscode.WorkspaceEdit();
                action.edit.insert(doc.uri, new vscode.Position(h.line, 0), `${h.indent}${hookTypeComment(h.phase)}\n`);
                action.diagnostics = this.hints.get(doc.uri)?.filter((d) => d.range.start.line === h.line) ?? [];
                action.isPreferred = true;
                return action;
            });
    }

    /** Writes jsconfig and types for a project that uses scripts. */
    setUp(root: string): void {
        const dir = path.join(root, '.hurl');
        fs.mkdirSync(path.join(dir, 'scripts'), { recursive: true });
        if (!fs.existsSync(path.join(dir, 'jsconfig.json'))) {
            fs.writeFileSync(path.join(dir, 'jsconfig.json'), JSCONFIG);
        }
        ignoreTypes(root);
        this.refresh(root);
    }

    /** Regenerates the types of a project that has `.hurl/scripts/`. */
    refresh(root: string): void {
        const dir = path.join(root, '.hurl');
        if (!fs.existsSync(path.join(dir, 'scripts'))) {
            return;
        }
        // A cloned project or hand-written scripts: turn on IntelliSense for them too. One
        // this extension wrote before plain scripts is brought up to date.
        const jsconfig = path.join(dir, 'jsconfig.json');
        if (!fs.existsSync(jsconfig) || isOldJsconfig(fs.readFileSync(jsconfig, 'utf8'))) {
            fs.writeFileSync(jsconfig, JSCONFIG);
        }
        ignoreTypes(root);
        const api = fs.readFileSync(path.join(this.extensionPath, 'types', 'hurl.d.ts'), 'utf8');
        writeIfChanged(path.join(dir, 'types', 'hurl.d.ts'), api);
        writeIfChanged(path.join(dir, 'types', 'project.d.ts'), projectTypes(collectVariables(root), readSettings(root).requiredSecrets, collectSteps(root), collectWorkspaceVariables(root)));
    }

    /** Refreshes the project of a file that just ran. */
    refreshFor(file: string): void {
        this.refresh(projectRoot(file));
    }

    private async refreshAll(): Promise<void> {
        const found = await vscode.workspace.findFiles('**/.hurl/scripts/*.js', '**/node_modules/**', 50);
        const roots = new Set(found.map((u) => path.dirname(path.dirname(path.dirname(u.fsPath)))));
        roots.forEach((r) => this.refresh(r));
    }

    /** Adds a `# @before` or `# @after` hook to the request under the cursor, creating the script. */
    private async addHook(uri?: vscode.Uri, line1?: number): Promise<void> {
        const editor = vscode.window.activeTextEditor;
        const doc = uri ? await vscode.workspace.openTextDocument(uri) : editor?.document;
        if (!doc || doc.languageId !== 'hurl' || doc.uri.scheme !== 'file') {
            void vscode.window.showWarningMessage('Open a .hurl file and place the cursor in a request.');
            return;
        }
        const entries = parseEntries(doc.getText());
        const cursor = line1 !== undefined ? line1 - 1 : editor?.selection.active.line ?? 0;
        const entry = entryAtLine(entries, cursor, doc.getText());
        if (!entry) {
            void vscode.window.showWarningMessage('The cursor is not inside a Hurl request.');
            return;
        }
        const phase = await vscode.window.showQuickPick(
            [
                { label: 'After the response', description: 'check the response, extract values', value: 'after' as const },
                { label: 'Before the request', description: 'compute values the request uses', value: 'before' as const },
                { label: 'When the request fails', description: 'retry, skip, continue or abort', value: 'onError' as const }
            ],
            { title: 'Add script hook' }
        );
        if (!phase) {
            return;
        }
        const root = projectRoot(doc.uri.fsPath);
        const scriptsDir = path.join(root, '.hurl', 'scripts');
        const existing = fs.existsSync(scriptsDir) ? fs.readdirSync(scriptsDir).filter((f) => f.endsWith('.js')) : [];
        const suggested = `${hookScriptBase(doc.getText(), entry, path.basename(doc.uri.fsPath, '.hurl'))}.${phase.value}.js`;
        const name = existing.length
            ? (await vscode.window.showQuickPick([{ label: `$(add) New script: ${suggested}`, value: suggested }, ...existing.map((f) => ({ label: f, value: f }))], { title: 'Script' }))?.value
            : await vscode.window.showInputBox({ title: 'New script in .hurl/scripts', value: suggested, validateInput: (v) => (/^[\w./-]+$/.test(v.trim()) ? undefined : 'Letters, digits, ., /, - and _') });
        if (!name) {
            return;
        }
        const file = /\.m?js$/.test(name.trim()) ? name.trim() : `${name.trim()}.js`;

        this.setUp(root);
        const script = path.join(scriptsDir, file);
        if (!fs.existsSync(script)) {
            fs.mkdirSync(path.dirname(script), { recursive: true });
            fs.writeFileSync(script, hookTemplate(phase.value));
        }
        const edit = new vscode.WorkspaceEdit();
        edit.insert(doc.uri, new vscode.Position(entry.line, 0), `# @${phase.value} ${file}\n`);
        await vscode.workspace.applyEdit(edit);
        await doc.save();
        await vscode.window.showTextDocument(vscode.Uri.file(script), { viewColumn: vscode.ViewColumn.Beside });
    }

    dispose(): void {
        this.subs.forEach((s) => s.dispose());
    }
}
