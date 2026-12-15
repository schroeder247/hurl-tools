import * as vscode from 'vscode';
import { parseEntries } from './model';
import { ResultStore } from './run';

/** Send, Run to here, Debug and (after a run) the last result above every entry. */
export class HurlCodeLensProvider implements vscode.CodeLensProvider {
    private readonly emitter = new vscode.EventEmitter<void>();
    readonly onDidChangeCodeLenses = this.emitter.event;

    constructor(store: ResultStore) {
        store.onDidChange(() => this.emitter.fire());
    }

    provideCodeLenses(document: vscode.TextDocument): vscode.CodeLens[] {
        if (!vscode.workspace.getConfiguration('hurl').get<boolean>('codeLens.enabled', true)) {
            return [];
        }
        const lenses: vscode.CodeLens[] = [];
        const entries = parseEntries(document.getText());
        if (entries.length > 1) {
            // File-level actions on the first line.
            const top = new vscode.Range(0, 0, 0, 0);
            lenses.push(
                new vscode.CodeLens(top, { title: `$(run-all) Run file (${entries.length} requests)`, command: 'hurl.runFile', arguments: [document.uri], tooltip: 'Run every request in this file' }),
                new vscode.CodeLens(top, { title: 'Run with profile…', command: 'hurl.runFileWithProfile', arguments: [document.uri] })
            );
        }
        for (const e of entries) {
            const range = new vscode.Range(e.line, 0, e.line, 0);
            const args = [document.uri, e.line + 1];
            lenses.push(
                new vscode.CodeLens(range, { title: '$(play) Send', command: 'hurl.sendRequest', arguments: args, tooltip: 'Run this entry and show the response' }),
                new vscode.CodeLens(range, { title: 'Run to here', command: 'hurl.runToHere', arguments: args, tooltip: 'Run every entry up to this one, so captures flow in' }),
                new vscode.CodeLens(range, { title: 'Debug', command: 'hurl.debugToHere', arguments: args })
            );
            if (e.index > 0) {
                lenses.push(new vscode.CodeLens(range, { title: 'Copy as cURL', command: 'hurl.copyAsCurl', arguments: args }));
            }
        }
        return lenses;
    }

    refresh(): void {
        this.emitter.fire();
    }
}

/** Shows the last result (status, time, assert failures) at the end of each request line. */
export class ResultDecorations implements vscode.Disposable {
    private readonly pass = vscode.window.createTextEditorDecorationType({
        after: { margin: '0 0 0 2em', color: new vscode.ThemeColor('testing.iconPassed') }
    });
    private readonly fail = vscode.window.createTextEditorDecorationType({
        after: { margin: '0 0 0 2em', color: new vscode.ThemeColor('testing.iconFailed') }
    });
    private readonly skipped = vscode.window.createTextEditorDecorationType({
        after: { margin: '0 0 0 2em', color: new vscode.ThemeColor('testing.iconSkipped') }
    });
    private skippedDecos: vscode.DecorationOptions[] = [];
    private readonly subs: vscode.Disposable[] = [];

    constructor(private readonly store: ResultStore) {
        this.subs.push(
            store.onDidChange(() => this.updateAll()),
            vscode.window.onDidChangeVisibleTextEditors(() => this.updateAll()),
            vscode.workspace.onDidChangeTextDocument((e) => {
                const ed = vscode.window.visibleTextEditors.find((v) => v.document === e.document);
                if (ed) {
                    this.update(ed);
                }
            })
        );
    }

    private updateAll(): void {
        vscode.window.visibleTextEditors.forEach((e) => this.update(e));
    }

    private update(editor: vscode.TextEditor): void {
        // Only .hurl files: notebook cells (vscode-notebook-cell) start at line 0 each,
        // so file line numbers would put one cell's result on another. Cells show their
        // own output instead.
        if (editor.document.languageId !== 'hurl' || editor.document.uri.scheme !== 'file') {
            return;
        }
        const results = this.store.forFile(editor.document.uri.fsPath);
        const ok: vscode.DecorationOptions[] = [];
        this.skippedDecos = [];
        const ko: vscode.DecorationOptions[] = [];
        for (const e of parseEntries(editor.document.getText())) {
            const r = results?.get(e.line + 1);
            if (!r) {
                continue;
            }
            const line = editor.document.lineAt(e.line);
            if (r.skipped) {
                // Skipped by a hook: neither passed nor failed.
                this.skippedDecos.push({ range: new vscode.Range(e.line, line.text.length, e.line, line.text.length), renderOptions: { after: { contentText: `skipped · ${r.skipped}` } } });
                continue;
            }
            const status = r.calls.at(-1)?.response.status;
            const failed = r.asserts.filter((a) => !a.success).length;
            const text = `${status ?? 'error'} · ${r.time} ms${failed ? ` · ${failed} failed` : ''}`;
            const deco = { range: new vscode.Range(e.line, line.text.length, e.line, line.text.length), renderOptions: { after: { contentText: text } } };
            (failed || !status ? ko : ok).push(deco);
        }
        editor.setDecorations(this.pass, ok);
        editor.setDecorations(this.fail, ko);
        editor.setDecorations(this.skipped, this.skippedDecos);
    }

    dispose(): void {
        this.subs.forEach((s) => s.dispose());
        this.pass.dispose();
        this.skipped.dispose();
        this.fail.dispose();
    }
}
