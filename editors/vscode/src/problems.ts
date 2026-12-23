import * as vscode from 'vscode';
import * as path from 'path';
import { RunProblem, runProblems } from './logFormat';
import { parseEntries } from './model';
import { projectRoot, ResultStore, RunResult } from './run';

/**
 * Failed asserts and run errors in the Problems panel, on the exact line. A run replaces
 * the problems of the requests it ran; editing a file clears its run problems, which
 * no longer match the text.
 */
export class RunDiagnostics implements vscode.Disposable {
    private readonly collection = vscode.languages.createDiagnosticCollection('hurl-run');
    /** Failures in files a script ran (hurl.run), shown there, by the file whose run it was. */
    private readonly nestedCollection = vscode.languages.createDiagnosticCollection('hurl-nested-run');
    private readonly nested = new Map<string, { uri: vscode.Uri; diagnostic: vscode.Diagnostic }[]>();
    private readonly subs: vscode.Disposable[];

    constructor(store: ResultStore) {
        this.subs = [
            store.onDidRecord((r) => this.update(r)),
            vscode.workspace.onDidChangeTextDocument((e) => {
                if (e.contentChanges.length && this.collection.has(e.document.uri)) {
                    this.collection.delete(e.document.uri);
                }
                if (e.contentChanges.length && this.nestedCollection.has(e.document.uri)) {
                    this.showNested(e.document.uri);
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
        const problems = runProblems(run);
        this.collection.set(uri, [...kept, ...problems.filter((p) => !p.file).map((p) => diagnosticOf(p, doc))]);

        this.nested.set(run.file, problems.flatMap((p) => {
            if (!p.file) {
                return [];
            }
            const file = path.resolve(projectRoot(run.file), p.file);
            const open = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === file);
            return [{ uri: vscode.Uri.file(file), diagnostic: diagnosticOf(p, open) }];
        }));
        this.showNested(uri);
    }

    /** Shows what is left in `nested` once `stale`, a file just edited or run itself, is out. */
    private showNested(stale: vscode.Uri): void {
        const byFile = new Map<string, [vscode.Uri, vscode.Diagnostic[]]>();
        for (const [run, list] of this.nested) {
            const left = list.filter((x) => x.uri.fsPath !== stale.fsPath);
            if (left.length) {
                this.nested.set(run, left);
            } else {
                this.nested.delete(run);
            }
            for (const { uri, diagnostic } of left) {
                const entry = byFile.get(uri.fsPath) ?? [uri, []];
                entry[1].push(diagnostic);
                byFile.set(uri.fsPath, entry);
            }
        }
        this.nestedCollection.clear();
        this.nestedCollection.set([...byFile.values()]);
    }

    dispose(): void {
        this.subs.forEach((s) => s.dispose());
        this.collection.dispose();
        this.nestedCollection.dispose();
    }
}

function diagnosticOf(p: RunProblem, doc: vscode.TextDocument | undefined): vscode.Diagnostic {
    const lineText = doc && p.line < doc.lineCount ? doc.lineAt(p.line).text : '';
    const end = lineText.length > p.column ? lineText.length : p.column + 1;
    const d = new vscode.Diagnostic(new vscode.Range(p.line, p.column, p.line, end), p.message, vscode.DiagnosticSeverity.Error);
    d.source = 'hurl';
    d.code = 'run';
    return d;
}
