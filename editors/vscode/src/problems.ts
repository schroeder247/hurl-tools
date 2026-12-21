import * as vscode from 'vscode';
import { runProblems } from './logFormat';
import { parseEntries } from './model';
import { ResultStore, RunResult } from './run';

/**
 * Failed asserts and run errors in the Problems panel, on the exact line. A run replaces
 * the problems of the requests it ran; editing a file clears its run problems, which
 * no longer match the text.
 */
export class RunDiagnostics implements vscode.Disposable {
    private readonly collection = vscode.languages.createDiagnosticCollection('hurl-run');
    private readonly subs: vscode.Disposable[];

    constructor(store: ResultStore) {
        this.subs = [
            store.onDidRecord((r) => this.update(r)),
            vscode.workspace.onDidChangeTextDocument((e) => {
                if (e.contentChanges.length && this.collection.has(e.document.uri)) {
                    this.collection.delete(e.document.uri);
                }
            })
        ];
    }

    private update(run: RunResult): void {
        const uri = vscode.Uri.file(run.file);
        const ran = run.files.flatMap((f) => f.entries.map((e) => e.line - 1));
        const doc = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === uri.fsPath);
        const entries = doc ? parseEntries(doc.getText()) : [];
        // Line ranges of the requests this run covered; a run that never started covers all.
        const covered = ran.length === 0
            ? [[0, Number.MAX_SAFE_INTEGER]]
            : ran.map((l) => {
                const e = entries.find((x) => x.line === l);
                return [l, e ? e.endLine : l];
            });
        // A whole-file (or up-to-a-line) run also covers the requests it didn't reach.
        if (run.ran && run.ran.atLine === undefined) {
            const to = run.ran.toLine;
            const last = to === undefined ? Number.MAX_SAFE_INTEGER : entries.find((e) => e.line <= to - 1 && to - 1 <= e.endLine)?.endLine ?? to - 1;
            covered.push([0, last]);
        }
        const inRun = (line: number) => covered.some(([a, b]) => line >= a && line <= b);

        const kept = (this.collection.get(uri) ?? []).filter((d) => !inRun(d.range.start.line));
        const fresh = runProblems(run).map((p) => {
            const lineText = doc && p.line < doc.lineCount ? doc.lineAt(p.line).text : '';
            const end = lineText.length > p.column ? lineText.length : p.column + 1;
            const d = new vscode.Diagnostic(new vscode.Range(p.line, p.column, p.line, end), p.message, vscode.DiagnosticSeverity.Error);
            d.source = 'hurl';
            d.code = 'run';
            return d;
        });
        this.collection.set(uri, [...kept, ...fresh]);
    }

    dispose(): void {
        this.subs.forEach((s) => s.dispose());
        this.collection.dispose();
    }
}
