import { execFile } from 'child_process';
import * as path from 'path';
import * as vscode from 'vscode';
import { applyEdits, modify } from 'jsonc-parser';
import { ConfigFinding, parseFindings, replacement, shown } from './configFindings';
import { ToolCommand } from './server';
import { findProjects } from './sidebar';

const SOURCE = 'Hurl config';
const enabled = () => vscode.workspace.getConfiguration('hurl.configCheck').get<boolean>('enabled', true);

/**
 * Problems in a project's own configuration (`.hurl/settings.json`, `.env` files, schemas,
 * the sync lock and cache), from `hurl-tools check --json`: the same check CI can run.
 * Shown in Problems with quick fixes; refreshed when anything under `.hurl/` changes.
 */
export class ConfigCheck implements vscode.Disposable, vscode.CodeActionProvider {
    private readonly diagnostics = vscode.languages.createDiagnosticCollection('hurl-config');
    /** Project root → its last findings. */
    private readonly results = new Map<string, ConfigFinding[]>();
    private readonly timers = new Map<string, NodeJS.Timeout>();
    private readonly disposables: vscode.Disposable[] = [];

    constructor(private readonly tool: () => ToolCommand) {
        const watcher = vscode.workspace.createFileSystemWatcher('**/.hurl/**');
        const onFile = (u: vscode.Uri) => {
            const root = rootOf(u.fsPath);
            if (root) {
                this.schedule(root);
            }
        };
        this.disposables.push(
            this.diagnostics,
            watcher, watcher.onDidChange(onFile), watcher.onDidCreate(onFile), watcher.onDidDelete(onFile),
            vscode.workspace.onDidOpenTextDocument(() => this.render()),
            vscode.workspace.onDidCloseTextDocument(() => this.render()),
            vscode.workspace.onDidChangeConfiguration((e) => e.affectsConfiguration('hurl.configCheck.enabled') && void this.checkAll()),
            vscode.languages.registerCodeActionsProvider([{ pattern: '**/.hurl/**' }], this, { providedCodeActionKinds: [vscode.CodeActionKind.QuickFix] }),
            vscode.commands.registerCommand('hurl.checkConfig', () => this.checkNow())
        );
        setTimeout(() => void this.checkAll(), 2500);
    }

    dispose(): void {
        this.timers.forEach((t) => clearTimeout(t));
        this.disposables.forEach((d) => d.dispose());
    }

    /** "Hurl: Check Project Configuration": checks every project and opens Problems. */
    async checkNow(): Promise<number> {
        await this.checkAll(true);
        const count = [...this.results.values()].reduce((n, f) => n + f.length, 0);
        if (count) {
            await vscode.commands.executeCommand('workbench.actions.view.problems');
        } else {
            void vscode.window.showInformationMessage('Hurl configuration: no problems found.');
        }
        return count;
    }

    private async checkAll(force = false): Promise<void> {
        if (!enabled() && !force) {
            this.results.clear();
            this.diagnostics.clear();
            return;
        }
        await Promise.all((await findProjects()).map((root) => this.check(root)));
    }

    private schedule(root: string): void {
        if (!enabled()) {
            return;
        }
        clearTimeout(this.timers.get(root));
        this.timers.set(root, setTimeout(() => void this.check(root), 800));
    }

    private async check(root: string): Promise<void> {
        const t = this.tool();
        const command = t.source === 'legacy-setting' ? 'hurl-tools' : t.command;
        const stdout = await new Promise<string>((resolve) => {
            execFile(command, ['check', '--json', '--root', root], { cwd: root, maxBuffer: 64 * 1024 * 1024, windowsHide: true }, (_err, out) => resolve(String(out ?? '')));
        });
        this.results.set(root, parseFindings(stdout));
        this.render();
    }

    /** Puts the findings in Problems, leaving schema errors in open JSON files to VS Code. */
    private render(): void {
        const open = new Set(vscode.workspace.textDocuments.filter((d) => d.languageId === 'json' || d.languageId === 'jsonc').map((d) => d.uri.fsPath));
        const byFile = new Map<string, vscode.Diagnostic[]>();
        for (const [root, findings] of this.results) {
            for (const f of findings) {
                const file = path.join(root, ...f.file.split('/'));
                if (!shown(f, open.has(file))) {
                    continue;
                }
                const range = new vscode.Range(f.line, f.column, f.endLine, Math.max(f.endColumn, f.line === f.endLine ? f.column + 1 : 0));
                const d = new vscode.Diagnostic(range, f.message, severity(f.severity));
                d.source = SOURCE;
                d.code = f.code;
                if (f.suggestion) {
                    (d as vscode.Diagnostic & { suggestion?: string }).suggestion = f.suggestion;
                }
                byFile.set(file, [...(byFile.get(file) ?? []), d]);
            }
        }
        this.diagnostics.clear();
        for (const [file, list] of byFile) {
            this.diagnostics.set(vscode.Uri.file(file), list);
        }
    }

    provideCodeActions(doc: vscode.TextDocument, _range: vscode.Range, context: vscode.CodeActionContext): vscode.CodeAction[] {
        const actions: vscode.CodeAction[] = [];
        for (const d of context.diagnostics.filter((x) => x.source === SOURCE)) {
            const suggestion = (d as vscode.Diagnostic & { suggestion?: string }).suggestion;
            if (suggestion) {
                const fix = new vscode.CodeAction(`Change to "${suggestion}"`, vscode.CodeActionKind.QuickFix);
                fix.edit = new vscode.WorkspaceEdit();
                // JSON keys and values are always quoted, whatever the range reads as right now.
                const json = /\.json$/i.test(doc.uri.fsPath) || /^jsonc?$/.test(doc.languageId);
                fix.edit.replace(doc.uri, d.range, json ? JSON.stringify(suggestion) : replacement(doc.getText(d.range), suggestion));
                fix.diagnostics = [d];
                fix.isPreferred = true;
                actions.push(fix);
            }
            if (d.code === 'schema-unreachable') {
                const fix = new vscode.CodeAction("Use Hurl's built-in schema (remove \"$schema\")", vscode.CodeActionKind.QuickFix);
                const text = doc.getText();
                const updated = applyEdits(text, modify(text, ['$schema'], undefined, { formattingOptions: { insertSpaces: true, tabSize: 2 } }));
                fix.edit = new vscode.WorkspaceEdit();
                fix.edit.replace(doc.uri, new vscode.Range(0, 0, doc.lineCount, 0), updated);
                fix.diagnostics = [d];
                fix.isPreferred = true;
                actions.push(fix);
            }
            if (d.code === 'env-duplicate' || d.code === 'env-syntax') {
                const fix = new vscode.CodeAction(d.code === 'env-duplicate' ? 'Remove this line' : 'Comment out this line', vscode.CodeActionKind.QuickFix);
                fix.edit = new vscode.WorkspaceEdit();
                const line = doc.lineAt(d.range.start.line);
                if (d.code === 'env-duplicate') {
                    fix.edit.delete(doc.uri, line.rangeIncludingLineBreak);
                } else {
                    fix.edit.insert(doc.uri, line.range.start, '# ');
                }
                fix.diagnostics = [d];
                actions.push(fix);
            }
        }
        return actions;
    }
}

function severity(s: ConfigFinding['severity']): vscode.DiagnosticSeverity {
    return s === 'error' ? vscode.DiagnosticSeverity.Error : s === 'warning' ? vscode.DiagnosticSeverity.Warning : vscode.DiagnosticSeverity.Information;
}

/** The project folder (the parent of `.hurl/`) of a file inside `.hurl/`. */
function rootOf(file: string): string | undefined {
    const parts = file.split(path.sep);
    const i = parts.lastIndexOf('.hurl');
    return i > 0 ? parts.slice(0, i).join(path.sep) || path.sep : undefined;
}
