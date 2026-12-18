import * as vscode from 'vscode';
import { anatomy as parse, EntryAnatomy, indentFolds } from './anatomy';

/** One parse per document version, shared by the headings, rules and folding. */
const cache = new WeakMap<vscode.TextDocument, { version: number; value: EntryAnatomy[] }>();
function anatomy(document: vscode.TextDocument): EntryAnatomy[] {
    const hit = cache.get(document);
    if (hit && hit.version === document.version) {
        return hit.value;
    }
    const value = parse(document.getText());
    cache.set(document, { version: document.version, value });
    return value;
}

/**
 * Shows the anatomy of each request with native editor features (Thomas preferred no text
 * headings, so the parts are marked by rules and folding only):
 * - a faint rule between requests and a dotted one between a request and its response,
 *   drawn under the line above so they stay above the next line's CodeLens;
 * - folding by request and by area.
 * `hurl.editor.anatomy` turns the rules off; folding stays.
 */

function enabled(): boolean {
    return vscode.workspace.getConfiguration('hurl').get<boolean>('editor.anatomy', true);
}

export class AnatomyFolding implements vscode.FoldingRangeProvider {
    provideFoldingRanges(document: vscode.TextDocument): vscode.FoldingRange[] {
        const ranges: vscode.FoldingRange[] = [];
        let lines: string[] | undefined;
        for (const e of anatomy(document)) {
            if (e.end > e.requestLine) {
                ranges.push(new vscode.FoldingRange(e.requestLine, e.end, vscode.FoldingRangeKind.Region));
            }
            for (const a of e.areas) {
                // A response folds down to the end of its request, sections included.
                const end = a.kind === 'response' ? e.end : a.end;
                if (end > a.start) {
                    ranges.push(new vscode.FoldingRange(a.start, end, vscode.FoldingRangeKind.Region));
                }
                if (a.kind === 'body') {
                    lines ??= document.getText().split(/\r?\n/);
                    for (const [s, e2] of indentFolds(lines, a.start, a.end)) {
                        if (s !== a.start || e2 !== a.end) {
                            ranges.push(new vscode.FoldingRange(s, e2));
                        }
                    }
                }
            }
        }
        return ranges;
    }
}

export class AnatomyRules implements vscode.Disposable {
    private readonly between = vscode.window.createTextEditorDecorationType({
        isWholeLine: true,
        borderWidth: '0 0 1px 0',
        borderStyle: 'solid',
        borderColor: new vscode.ThemeColor('editorIndentGuide.background1'),
    });
    private readonly response = vscode.window.createTextEditorDecorationType({
        isWholeLine: true,
        borderWidth: '0 0 1px 0',
        borderStyle: 'dotted',
        borderColor: new vscode.ThemeColor('editorIndentGuide.background1'),
    });
    private readonly subs: vscode.Disposable[] = [];
    private timer: NodeJS.Timeout | undefined;

    constructor() {
        this.subs.push(
            vscode.window.onDidChangeVisibleTextEditors(() => this.updateAll()),
            vscode.workspace.onDidChangeTextDocument((e) => {
                if (e.document.languageId === 'hurl') {
                    clearTimeout(this.timer);
                    this.timer = setTimeout(() => this.updateAll(), 150);
                }
            }),
            vscode.workspace.onDidChangeConfiguration((e) => {
                if (e.affectsConfiguration('hurl.editor.anatomy')) {
                    this.updateAll();
                }
            })
        );
        this.updateAll();
    }

    updateAll(): void {
        vscode.window.visibleTextEditors.forEach((e) => this.update(e));
    }

    private update(editor: vscode.TextEditor): void {
        if (editor.document.languageId !== 'hurl') {
            return;
        }
        const between: vscode.Range[] = [];
        const response: vscode.Range[] = [];
        if (enabled()) {
            for (const e of anatomy(editor.document)) {
                // Rules sit under the line above, so they also stay above the CodeLens of
                // the line below.
                if (e.index > 1 && e.top > 0) {
                    between.push(new vscode.Range(e.top - 1, 0, e.top - 1, 0));
                }
                for (const a of e.areas) {
                    if (a.kind === 'response') {
                        response.push(new vscode.Range(a.start - 1, 0, a.start - 1, 0));
                    }
                }
            }
        }
        editor.setDecorations(this.between, between);
        editor.setDecorations(this.response, response);
    }

    dispose(): void {
        clearTimeout(this.timer);
        this.subs.forEach((s) => s.dispose());
        this.between.dispose();
        this.response.dispose();
    }
}

export function registerAnatomy(): vscode.Disposable[] {
    const selector: vscode.DocumentSelector = { language: 'hurl' };
    return [vscode.languages.registerFoldingRangeProvider(selector, new AnatomyFolding()), new AnatomyRules()];
}
