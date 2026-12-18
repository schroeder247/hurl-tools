import * as vscode from 'vscode';
import { anatomy } from './anatomy';

/**
 * Shows the anatomy of each request with native editor features:
 * - a quiet heading above each area that has no heading of its own (Headers, Body · JSON,
 *   Response), as a CodeLens without a command;
 * - a faint rule between requests and a dotted one between a request and its response,
 *   drawn under the line above so they stay above the next line's CodeLens;
 * - folding by request and by area.
 * `hurl.editor.anatomy` turns the headings and rules off; folding stays.
 */

const HEADED: ReadonlySet<string> = new Set(['headers', 'body', 'response']);

function enabled(): boolean {
    return vscode.workspace.getConfiguration('hurl').get<boolean>('editor.anatomy', true);
}

export class AnatomyHeadings implements vscode.CodeLensProvider {
    private readonly emitter = new vscode.EventEmitter<void>();
    readonly onDidChangeCodeLenses = this.emitter.event;

    provideCodeLenses(document: vscode.TextDocument): vscode.CodeLens[] {
        if (!enabled()) {
            return [];
        }
        const lenses: vscode.CodeLens[] = [];
        for (const e of anatomy(document.getText())) {
            for (const a of e.areas) {
                if (HEADED.has(a.kind)) {
                    // No command: a heading, not a button.
                    lenses.push(new vscode.CodeLens(new vscode.Range(a.start, 0, a.start, 0), { title: a.label, command: '' }));
                }
            }
        }
        return lenses;
    }

    refresh(): void {
        this.emitter.fire();
    }
}

export class AnatomyFolding implements vscode.FoldingRangeProvider {
    provideFoldingRanges(document: vscode.TextDocument): vscode.FoldingRange[] {
        const ranges: vscode.FoldingRange[] = [];
        for (const e of anatomy(document.getText())) {
            if (e.end > e.requestLine) {
                ranges.push(new vscode.FoldingRange(e.requestLine, e.end, vscode.FoldingRangeKind.Region));
            }
            for (const a of e.areas) {
                // A response folds down to the end of its request, sections included.
                const end = a.kind === 'response' ? e.end : a.end;
                if (end > a.start) {
                    ranges.push(new vscode.FoldingRange(a.start, end, vscode.FoldingRangeKind.Region));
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
            for (const e of anatomy(editor.document.getText())) {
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
    const headings = new AnatomyHeadings();
    const selector: vscode.DocumentSelector = { language: 'hurl' };
    return [
        vscode.languages.registerCodeLensProvider(selector, headings),
        vscode.languages.registerFoldingRangeProvider(selector, new AnatomyFolding()),
        new AnatomyRules(),
        vscode.workspace.onDidChangeConfiguration((e) => {
            if (e.affectsConfiguration('hurl.editor.anatomy')) {
                headings.refresh();
            }
        }),
    ];
}
