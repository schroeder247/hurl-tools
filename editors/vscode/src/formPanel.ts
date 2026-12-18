import * as path from 'path';
import * as vscode from 'vscode';
import { formEdit, FormOp, parseRequestForm } from './formModel';
import { FormState, renderFormHtml, RequestSchemas } from './formView';
import { parseEntries } from './model';
import { hurlColumn, webviewAssets, webviewOptions } from './response';

/** Asks the language server what the project's schemas say about a request. */
export type SchemaSource = (uri: vscode.Uri, line: number) => Promise<RequestSchemas | undefined>;

/**
 * The request form: one panel beside the editor that shows the request under the cursor
 * as headers, query and body rows. The .hurl text stays the source of truth: every change
 * in the form is a small edit of the document (undoable, unsaved like any typing), and
 * every change of the document renders the form again.
 */
export class FormPanel implements vscode.Disposable {
    static readonly viewType = 'hurl.form';
    private static current: FormPanel | undefined;
    private readonly subs: vscode.Disposable[] = [];
    private refreshTimer: NodeJS.Timeout | undefined;
    private schemaKey = '';
    private schemas: RequestSchemas | undefined;

    private constructor(
        private readonly panel: vscode.WebviewPanel,
        private doc: vscode.TextDocument,
        /** 0-based line of the request the form shows. */
        private line: number,
        private readonly schemaSource: SchemaSource
    ) {
        panel.webview.html = renderFormHtml(webviewAssets(panel.webview), this.state());
        panel.onDidDispose(() => this.dispose(), null, this.subs);
        panel.webview.onDidReceiveMessage((m) => void this.onMessage(m), null, this.subs);
        vscode.workspace.onDidChangeTextDocument((e) => {
            if (e.document !== this.doc) {
                return;
            }
            // Keep following the same request when lines above it change.
            for (const c of e.contentChanges) {
                if (c.range.end.line < this.line || (c.range.end.line === this.line && c.range.end.character === 0 && c.range.start.line < this.line)) {
                    const added = c.text.split(/\r?\n/).length - 1;
                    this.line += added - (c.range.end.line - c.range.start.line);
                }
            }
            this.refresh();
        }, null, this.subs);
        vscode.window.onDidChangeTextEditorSelection((e) => {
            // Hidden behind a response tab, the form still follows, so it is current when shown.
            if (e.textEditor.document.languageId !== 'hurl') {
                return;
            }
            const line = requestLineAt(e.textEditor.document, e.selections[0].active.line);
            if (line !== undefined && (e.textEditor.document !== this.doc || line !== this.line)) {
                this.doc = e.textEditor.document;
                this.line = line;
                this.refresh(0);
            }
        }, null, this.subs);
        vscode.workspace.onDidSaveTextDocument((d) => {
            // Schemas may have changed on disk.
            if (d.uri.fsPath.includes(`${path.sep}.hurl${path.sep}`)) {
                this.schemaKey = '';
                this.refresh();
            }
        }, null, this.subs);
        void this.loadSchemas();
    }

    /** Opens the form for the request at `line` (0-based) of `doc`, or moves it there. */
    static show(doc: vscode.TextDocument, line: number, schemaSource: SchemaSource): FormPanel | undefined {
        const req = requestLineAt(doc, line);
        if (req === undefined) {
            void vscode.window.showInformationMessage('Put the cursor in a request to edit it as a form.');
            return undefined;
        }
        const existing = FormPanel.current;
        if (existing) {
            existing.doc = doc;
            existing.line = req;
            existing.panel.reveal(undefined, true);
            existing.refresh(0);
            return existing;
        }
        const panel = vscode.window.createWebviewPanel(FormPanel.viewType, 'Request Form', { viewColumn: hurlColumn(), preserveFocus: true }, webviewOptions());
        panel.iconPath = new vscode.ThemeIcon('symbol-field');
        FormPanel.current = new FormPanel(panel, doc, req, schemaSource);
        return FormPanel.current;
    }

    static get active(): FormPanel | undefined {
        return FormPanel.current;
    }

    /** What the form shows now (for tests). */
    state(): FormState {
        const text = this.doc.getText();
        const vars = new Set<string>();
        for (const e of parseEntries(text)) {
            e.captures.forEach((c) => vars.add(c));
            e.uses.forEach((u) => vars.add(u));
        }
        return {
            fileName: path.basename(this.doc.uri.fsPath),
            form: parseRequestForm(text, this.line),
            schemas: this.schemas,
            variables: [...vars].sort()
        };
    }

    private refresh(delay = 30): void {
        clearTimeout(this.refreshTimer);
        this.refreshTimer = setTimeout(() => {
            const state = this.state();
            this.panel.title = state.form ? `Form: ${state.fileName}:${state.form.line + 1}` : 'Request Form';
            void this.panel.webview.postMessage({ type: 'state', state });
            void this.loadSchemas();
        }, delay);
    }

    private async loadSchemas(): Promise<void> {
        const form = parseRequestForm(this.doc.getText(), this.line);
        // The request line names the schema (method and URL): ask again only when it changes.
        const key = `${this.doc.uri.toString()}#${form?.method} ${form?.url}`;
        if (!form || key === this.schemaKey) {
            return;
        }
        this.schemaKey = key;
        try {
            const schemas = await this.schemaSource(this.doc.uri, form.line);
            if (key === this.schemaKey) {
                this.schemas = schemas;
                void this.panel.webview.postMessage({ type: 'state', state: this.state() });
            }
        } catch {
            // No language server: the form works without schemas.
        }
    }

    private queue: Promise<unknown> = Promise.resolve();

    /**
     * Applies one form change to the document. Returns whether the text changed. Changes
     * run one at a time: each is computed on the text the previous one left.
     */
    apply(op: FormOp): Promise<boolean> {
        const next = this.queue.then(() => this.applyNow(op), () => this.applyNow(op));
        this.queue = next;
        return next;
    }

    private async applyNow(op: FormOp): Promise<boolean> {
        const e = formEdit(this.doc.getText(), this.line, op);
        if (!e) {
            return false;
        }
        const eol = this.doc.eol === vscode.EndOfLine.CRLF ? '\r\n' : '\n';
        const edit = new vscode.WorkspaceEdit();
        if (e.start === e.end) {
            // Insert whole lines before line `start` (or after the last line).
            if (e.start >= this.doc.lineCount) {
                edit.insert(this.doc.uri, this.doc.lineAt(this.doc.lineCount - 1).range.end, eol + e.lines.join(eol));
            } else {
                edit.insert(this.doc.uri, new vscode.Position(e.start, 0), e.lines.map((l) => l + eol).join(''));
            }
        } else if (e.lines.length === 0) {
            // Delete whole lines, with their line breaks.
            const range = e.end < this.doc.lineCount
                ? new vscode.Range(e.start, 0, e.end, 0)
                : new vscode.Range(this.doc.lineAt(Math.max(e.start - 1, 0)).range.end, this.doc.lineAt(e.end - 1).range.end);
            edit.delete(this.doc.uri, range);
        } else {
            edit.replace(this.doc.uri, new vscode.Range(e.start, 0, e.end - 1, this.doc.lineAt(e.end - 1).text.length), e.lines.join(eol));
        }
        return vscode.workspace.applyEdit(edit);
    }

    private async onMessage(m: { type: string; op?: FormOp; line?: number; path?: string; row?: FormOp & { op: 'set' } }): Promise<void> {
        switch (m.type) {
            case 'op':
                if (m.op) {
                    await this.apply(m.op);
                }
                return;
            case 'send':
                await vscode.commands.executeCommand('hurl.sendRequest', this.doc.uri, this.line + 1);
                return;
            case 'reveal': {
                const ed = await vscode.window.showTextDocument(this.doc, { viewColumn: this.editorColumn(), preserveFocus: false });
                const pos = new vscode.Position(m.line ?? this.line, 0);
                ed.selection = new vscode.Selection(pos, pos);
                ed.revealRange(new vscode.Range(pos, pos), vscode.TextEditorRevealType.InCenterIfOutsideViewport);
                return;
            }
            case 'openSchema':
                if (m.path) {
                    await vscode.window.showTextDocument(vscode.Uri.file(m.path), { viewColumn: this.editorColumn() });
                }
                return;
            case 'browse':
                if (m.row) {
                    await this.browse(m.row);
                }
                return;
            case 'insertJson':
                await this.insertJson();
                return;
        }
    }

    /** Picks a file for a multipart row; the path is written relative to the .hurl file. */
    private async browse(row: FormOp & { op: 'set' }): Promise<void> {
        const dir = path.dirname(this.doc.uri.fsPath);
        const picked = await vscode.window.showOpenDialog({
            title: `File for ${row.name}`,
            defaultUri: vscode.Uri.file(row.value ? path.resolve(dir, row.value) : dir),
            canSelectMany: false,
            openLabel: 'Use File'
        });
        if (picked?.[0]) {
            const rel = path.relative(dir, picked[0].fsPath).split(path.sep).join('/');
            await this.apply({ ...row, value: rel, file: true });
        }
    }

    /**
     * Writes the JSON schema's snippet as the body, in the text editor, so Tab moves through
     * its fields with completion at each one.
     */
    async insertJson(): Promise<void> {
        const snippet = this.schemas?.json?.snippet;
        const form = parseRequestForm(this.doc.getText(), this.line);
        if (!snippet || !form) {
            return;
        }
        const ed = await vscode.window.showTextDocument(this.doc, { viewColumn: this.editorColumn(), preserveFocus: false });
        // After the request sections, before the response.
        let at = form.requestEnd;
        while (at > form.line + 1 && this.doc.lineAt(at - 1).text.trim() === '') {
            at--;
        }
        const pos = at >= this.doc.lineCount ? this.doc.lineAt(this.doc.lineCount - 1).range.end : new vscode.Position(at, 0);
        const lead = at >= this.doc.lineCount ? '\n' : '';
        const trail = at >= this.doc.lineCount ? '' : '\n';
        await ed.insertSnippet(new vscode.SnippetString(lead + snippet + trail), pos);
    }

    private editorColumn(): vscode.ViewColumn {
        return vscode.window.visibleTextEditors.find((e) => e.document === this.doc)?.viewColumn ?? vscode.ViewColumn.One;
    }

    dispose(): void {
        if (FormPanel.current === this) {
            FormPanel.current = undefined;
        }
        clearTimeout(this.refreshTimer);
        this.subs.forEach((d) => d.dispose());
        this.panel.dispose();
    }
}

/** The 0-based request line of the entry at `line`, if any. */
function requestLineAt(doc: vscode.TextDocument, line: number): number | undefined {
    return parseRequestForm(doc.getText(), line)?.line;
}

/** Section headers that get an "Edit as Form" lens. */
const FORM_SECTION = /^\s*\[(Query|QueryStringParams|Form|FormParams|Multipart|MultipartFormData)\]/;

export class FormCodeLensProvider implements vscode.CodeLensProvider {
    provideCodeLenses(doc: vscode.TextDocument): vscode.CodeLens[] {
        const cfg = vscode.workspace.getConfiguration('hurl');
        if (!cfg.get<boolean>('codeLens.enabled', true) || !cfg.get<boolean>('form.codeLens', true)) {
            return [];
        }
        const out: vscode.CodeLens[] = [];
        for (let i = 0; i < doc.lineCount; i++) {
            if (FORM_SECTION.test(doc.lineAt(i).text)) {
                out.push(new vscode.CodeLens(new vscode.Range(i, 0, i, 0), {
                    title: '$(edit) Edit as Form',
                    command: 'hurl.editForm',
                    arguments: [doc.uri, i + 1],
                    tooltip: 'Edit headers, query and body fields in a form that stays in sync with this file'
                }));
            }
        }
        return out;
    }
}

export function registerFormPanel(context: vscode.ExtensionContext, schemaSource: SchemaSource): void {
    context.subscriptions.push(
        vscode.languages.registerCodeLensProvider({ language: 'hurl', scheme: 'file' }, new FormCodeLensProvider()),
        vscode.commands.registerCommand('hurl.editForm', async (uri?: vscode.Uri, line1?: number) => {
            let doc: vscode.TextDocument | undefined;
            let line = 0;
            if (uri instanceof vscode.Uri) {
                doc = await vscode.workspace.openTextDocument(uri);
                line = Math.max((line1 ?? 1) - 1, 0);
            } else {
                const ed = vscode.window.activeTextEditor;
                if (ed?.document.languageId === 'hurl') {
                    doc = ed.document;
                    line = ed.selection.active.line;
                }
            }
            if (!doc) {
                void vscode.window.showInformationMessage('Open a .hurl file and put the cursor in a request to edit it as a form.');
                return;
            }
            FormPanel.show(doc, line, schemaSource);
        }),
        { dispose: () => FormPanel.active?.dispose() }
    );
}
