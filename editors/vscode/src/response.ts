import * as path from 'path';
import * as vscode from 'vscode';
import * as fs from 'fs';
import { parseJson } from './json';
import { HurlEntryResult } from './run';
import { movedResult } from './runResults';
import { bodyFileName, formatBytes, responseBytes } from './responseBody';
import { openResponseInEditor, responseDocs } from './responseDocs';
import { valueAtPath } from './responseQuery';
import { renderResponseHtml } from './responseView';
import { WebviewAssets } from './webviewKit';

/**
 * The editor group for Hurl's panels (responses, pipeline, request form, response diffs and
 * responses opened as text): the group that
 * already shows one, else beside the active editor. Reusing it keeps the .hurl editor wide
 * instead of adding a column per panel.
 */
export function hurlColumn(): vscode.ViewColumn {
    // Never the group of the .hurl file being edited, which a panel would cover.
    const editing = vscode.window.activeTextEditor?.document.uri.scheme === 'file' ? vscode.window.activeTextEditor.viewColumn : undefined;
    for (const g of vscode.window.tabGroups.all) {
        if (g.viewColumn !== editing && g.tabs.some((t) => (t.input instanceof vscode.TabInputWebview && /hurl\.(response|pipeline|form)$/.test(t.input.viewType))
            || (t.input instanceof vscode.TabInputTextDiff && t.input.modified.scheme === 'hurl-response')
            || (t.input instanceof vscode.TabInputText && t.input.uri.scheme === 'hurl-response'))) {
            return g.viewColumn;
        }
    }
    return vscode.ViewColumn.Beside;
}

/** What a response panel shows: one entry's result in one file. */
export interface ResponseSource {
    file: string;
    /** 1-based request line of the entry. */
    line: number;
    result: HurlEntryResult;
}

/**
 * Response viewer: a webview with Body, Headers, Cookies, Timings, Asserts, Captures and
 * cURL tabs. One preview panel is reused, like VS Code's preview editors; "Pin" keeps a
 * response open in its own tab.
 */
export class ResponsePanel {
    static readonly viewType = 'hurl.response';
    private static preview: ResponsePanel | undefined;
    private static readonly all = new Set<ResponsePanel>();
    /** The request line the page was rendered with; edits may have moved the request since. */
    private renderedLine = 0;

    private constructor(
        private readonly panel: vscode.WebviewPanel,
        public source: ResponseSource,
        private pinned: boolean
    ) {
        ResponsePanel.all.add(this);
        panel.onDidDispose(() => {
            ResponsePanel.all.delete(this);
            if (ResponsePanel.preview === this) {
                ResponsePanel.preview = undefined;
            }
        });
        panel.webview.onDidReceiveMessage((m: { type: string; line?: number; text?: string }) => {
            if (m.type === 'pin') {
                this.pin();
            } else if (m.type === 'unpin') {
                this.unpin();
            } else if (m.type === 'reveal' && m.line) {
                void revealLine(this.source.file, m.line + this.source.line - this.renderedLine);
            } else if (m.type === 'showLog') {
                void vscode.commands.executeCommand('hurl.showLog');
            } else if (m.type === 'copyCurl') {
                void vscode.env.clipboard.writeText(this.source.result.curl_cmd);
                void vscode.window.setStatusBarMessage('Copied cURL command', 2000);
            } else if (m.type === 'copy' && m.text !== undefined) {
                void vscode.env.clipboard.writeText(m.text);
                void vscode.window.setStatusBarMessage('Copied', 2000);
            } else if (m.type === 'saveBody') {
                void this.saveBody();
            } else if (m.type === 'openInEditor') {
                void this.openInEditor();
            }
        });
        this.render();
    }

    /** Shows `source` in the preview panel, creating it if needed. */
    static show(source: ResponseSource, preserveFocus = true): void {
        const existing = ResponsePanel.preview;
        if (existing) {
            existing.source = source;
            existing.render();
            existing.panel.reveal(undefined, preserveFocus);
            return;
        }
        const panel = vscode.window.createWebviewPanel(
            ResponsePanel.viewType,
            ResponsePanel.title(source, false),
            { viewColumn: hurlColumn(), preserveFocus },
            webviewOptions()
        );
        panel.iconPath = new vscode.ThemeIcon('globe');
        ResponsePanel.preview = new ResponsePanel(panel, source, false);
    }

    /** The panel a webview context-menu command came from: the active one, else the preview. */
    static current(): ResponsePanel | undefined {
        for (const p of ResponsePanel.all) {
            if (p.panel.active) {
                return p;
            }
        }
        return ResponsePanel.preview;
    }

    /** Switches this panel to one of its tabs, as a click on it does. */
    showTab(tab: string): Thenable<boolean> {
        return this.panel.webview.postMessage({ type: 'tab', tab });
    }

    /** Refreshes every open panel showing an entry of `file` from `lookup`. */
    static refresh(file: string, lookup: (line: number) => HurlEntryResult | undefined): void {
        for (const p of ResponsePanel.all) {
            if (!p.pinned && path.resolve(p.source.file) === path.resolve(file)) {
                const r = lookup(p.source.line);
                if (r) {
                    // The same result, only moved by an edit, needs no new page.
                    const same = r.calls === p.source.result.calls;
                    p.source = { ...p.source, result: r };
                    if (!same) {
                        p.render();
                    }
                }
            }
        }
    }

    /** Keeps panels, pinned ones too, on their requests after an edit moved them. */
    static moved(file: string, lines: Map<number, number>): void {
        for (const p of ResponsePanel.all) {
            const to = path.resolve(p.source.file) === path.resolve(file) ? lines.get(p.source.line) : undefined;
            if (to !== undefined) {
                p.source = { ...p.source, line: to, result: movedResult(p.source.result, to) };
            }
        }
    }

    /** The value at `jsonPath` (as the tree writes paths) in this panel's JSON body. */
    jsonValueAt(jsonPath: string): unknown {
        const text = this.source.result.calls.at(-1)?.response.bodyText;
        try {
            return text === undefined ? undefined : valueAtPath(parseJson(text), jsonPath);
        } catch {
            return undefined;
        }
    }

    /** Asks where to save the response body, then writes its bytes there. */
    async saveBody(): Promise<void> {
        const body = responseBytes(this.source.result);
        if (!body) {
            void vscode.window.showInformationMessage('This response has no body to save.');
            return;
        }
        const res = this.source.result.calls.at(-1)?.response;
        const name = bodyFileName(res?.headers ?? []);
        const target = await vscode.window.showSaveDialog({
            title: 'Save Response Body',
            saveLabel: 'Save Body',
            defaultUri: vscode.Uri.file(path.join(path.dirname(this.source.file), name))
        });
        if (target) {
            await vscode.workspace.fs.writeFile(target, body);
            vscode.window.setStatusBarMessage(`Saved ${path.basename(target.fsPath)} (${formatBytes(body.length)})`, 3000);
        }
    }

    /**
     * Opens the body in a read-only editor in its own language. It follows new runs of the
     * request unless this panel is pinned; "Save As…" gives an editable copy.
     */
    async openInEditor(): Promise<vscode.TextEditor> {
        const { file, line, result } = this.source;
        const uri = this.pinned
            ? responseDocs.add(`${path.basename(file)}:${line} response (pinned)`, result, false)
            : responseDocs.follow(file, line, result);
        return openResponseInEditor(uri, hurlColumn());
    }

    private pin(): void {
        if (this.pinned) {
            return;
        }
        this.pinned = true;
        if (ResponsePanel.preview === this) {
            ResponsePanel.preview = undefined;
        }
        this.panel.title = ResponsePanel.title(this.source, true);
        this.render();
    }

    /** Makes this panel the preview again; the current preview, if any, closes. */
    private unpin(): void {
        if (!this.pinned) {
            return;
        }
        const old = ResponsePanel.preview;
        this.pinned = false;
        ResponsePanel.preview = this;
        if (old && old !== this) {
            old.panel.dispose();
        }
        this.render();
    }

    private static title(s: ResponseSource, pinned: boolean): string {
        const call = s.result.calls.at(-1);
        const status = call ? ` ${call.response.status}` : '';
        return `${pinned ? '' : 'Response: '}${path.basename(s.file)}:${s.line}${status}`;
    }

    private render(): void {
        this.panel.title = ResponsePanel.title(this.source, this.pinned);
        this.renderedLine = this.source.line;
        this.panel.webview.html = renderHtml(this.panel.webview, this.source, this.pinned);
    }
}

async function revealLine(file: string, line1: number): Promise<void> {
    const doc = await vscode.workspace.openTextDocument(file);
    const pos = new vscode.Position(Math.max(line1 - 1, 0), 0);
    await vscode.window.showTextDocument(doc, { selection: new vscode.Range(pos, pos), viewColumn: vscode.ViewColumn.One });
}

/** Where the webview loads its assets (codicons) from; set once at activation. */
let extensionUri: vscode.Uri | undefined;

export function setWebviewAssetRoot(uri: vscode.Uri): void {
    extensionUri = uri;
}

/** The roots and asset URIs every Hurl webview needs. */
export function webviewAssets(webview: vscode.Webview): WebviewAssets {
    const root = extensionUri ?? vscode.Uri.file(path.join(__dirname, '..'));
    return {
        cspSource: webview.cspSource,
        codiconsUri: webview.asWebviewUri(vscode.Uri.joinPath(root, 'media', 'codicons', 'codicon.css')).toString()
    };
}

export function webviewOptions(): vscode.WebviewOptions & vscode.WebviewPanelOptions {
    const root = extensionUri ?? vscode.Uri.file(path.join(__dirname, '..'));
    return { enableScripts: true, retainContextWhenHidden: true, localResourceRoots: [vscode.Uri.joinPath(root, 'media')] };
}

function renderHtml(webview: vscode.Webview, s: ResponseSource, pinned: boolean): string {
    let source = '';
    try {
        source = fs.readFileSync(s.file, 'utf8');
    } catch {
        // The file moved or is gone: asserts show line numbers only.
    }
    return renderResponseHtml(webviewAssets(webview), { ...s, pinned, source });
}
