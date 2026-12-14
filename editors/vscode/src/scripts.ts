import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { entryAtLine, parseEntries } from './model';
import { collectSteps, hookTemplate, JSCONFIG, parseDotenv, projectTypes, readSettings } from './project';
import { projectRoot } from './run';

/** Variables a hook can read: env files, settings (base and every profile) and cached captures. */
function collectVariables(root: string): Record<string, unknown> {
    const dir = path.join(root, '.hurl');
    const vars: Record<string, unknown> = {};
    let files: string[] = [];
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
        const settings = JSON.parse(fs.readFileSync(path.join(dir, 'settings.json'), 'utf8')) as {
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

/** Makes sure `.hurl/types/` and `.hurl/.gitignore` ignore generated types. */
function ignoreTypes(root: string): void {
    const ignore = path.join(root, '.hurl', '.gitignore');
    let text = '';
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

    constructor(private readonly extensionPath: string) {
        this.subs.push(
            vscode.commands.registerCommand('hurl.addHook', (uri?: vscode.Uri, line1?: number) => this.addHook(uri, line1))
        );
        void this.refreshAll();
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
        const api = fs.readFileSync(path.join(this.extensionPath, 'types', 'hurl.d.ts'), 'utf8');
        writeIfChanged(path.join(dir, 'types', 'hurl.d.ts'), api);
        writeIfChanged(path.join(dir, 'types', 'project.d.ts'), projectTypes(collectVariables(root), readSettings(root).requiredSecrets, collectSteps(root)));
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
        const entry = entryAtLine(entries, cursor);
        if (!entry) {
            void vscode.window.showWarningMessage('The cursor is not inside a Hurl request.');
            return;
        }
        const phase = await vscode.window.showQuickPick(
            [
                { label: 'After the response', description: 'check the response, extract values', value: 'after' as const },
                { label: 'Before the request', description: 'compute values the request uses', value: 'before' as const }
            ],
            { title: 'Add script hook' }
        );
        if (!phase) {
            return;
        }
        const root = projectRoot(doc.uri.fsPath);
        const scriptsDir = path.join(root, '.hurl', 'scripts');
        const existing = fs.existsSync(scriptsDir) ? fs.readdirSync(scriptsDir).filter((f) => f.endsWith('.js')) : [];
        const slug = (entry.url.replace(/\{\{[^}]*\}\}/g, '').split(/[/?#]/).filter(Boolean).pop() ?? 'request').replace(/[^A-Za-z0-9_-]/g, '');
        const suggested = `${slug || 'request'}.${phase.value}.js`;
        const name = existing.length
            ? (await vscode.window.showQuickPick([{ label: `$(add) New script: ${suggested}`, value: suggested }, ...existing.map((f) => ({ label: f, value: f }))], { title: 'Script' }))?.value
            : await vscode.window.showInputBox({ title: 'New script in .hurl/scripts', value: suggested, validateInput: (v) => (/^[\w./-]+\.js$/.test(v) ? undefined : 'Use a .js file name') });
        if (!name) {
            return;
        }

        this.setUp(root);
        const script = path.join(scriptsDir, name);
        if (!fs.existsSync(script)) {
            fs.mkdirSync(path.dirname(script), { recursive: true });
            fs.writeFileSync(script, hookTemplate(phase.value));
        }
        const edit = new vscode.WorkspaceEdit();
        edit.insert(doc.uri, new vscode.Position(entry.line, 0), `# @${phase.value} ${name}\n`);
        await vscode.workspace.applyEdit(edit);
        await vscode.window.showTextDocument(vscode.Uri.file(script), { viewColumn: vscode.ViewColumn.Beside });
    }

    dispose(): void {
        this.subs.forEach((s) => s.dispose());
    }
}
