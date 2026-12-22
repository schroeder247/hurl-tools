import * as path from 'path';
import * as vscode from 'vscode';
import { HurlEntryResult } from './run';
import { ResponseText, responseBody, responseForDiff } from './responseText';

/**
 * Read-only `hurl-response:` documents: a response body opened in an editor (in its own
 * language, so folding, search, outline and "Save As…" all work) and the two sides of a
 * response diff. VS Code never lets a person edit a content-provider document; "Save As…"
 * or Save Body gives an editable copy.
 *
 * A document opened from the response viewer is live: it follows the latest result of
 * the same request, like the viewer does.
 */
export class ResponseDocs implements vscode.TextDocumentContentProvider {
    static readonly scheme = 'hurl-response';
    private readonly docs = new Map<string, string>();
    /** Live documents: id → the request they follow. */
    private readonly live = new Map<string, { file: string; line: number; ext: string; uri: vscode.Uri }>();
    private readonly changed = new vscode.EventEmitter<vscode.Uri>();
    readonly onDidChange = this.changed.event;
    private next = 0;

    /** A snapshot document of one response. `diff` adds status and headers as comments. */
    add(title: string, entry: HurlEntryResult, diff = true): vscode.Uri {
        return this.put(title, diff ? responseForDiff(entry) : responseBody(entry));
    }

    /** A snapshot document of any text, for a whole-run diff. */
    put(title: string, doc: ResponseText): vscode.Uri {
        const id = String(this.next++);
        this.docs.set(id, doc.text);
        return this.uri(title, id, doc.ext);
    }

    /** A document that follows the latest response of `file` at `line` (1-based). */
    follow(file: string, line: number, entry: HurlEntryResult): vscode.Uri {
        const body = responseBody(entry);
        const id = `live:${path.resolve(file)}:${line}:${body.ext}`;
        this.docs.set(id, body.text);
        const uri = this.uri(`${path.basename(file)}:${line} response`, id, body.ext);
        this.live.set(id, { file: path.resolve(file), line, ext: body.ext, uri });
        return uri;
    }

    /** Keeps live documents on their requests after an edit moved them. */
    moved(file: string, lines: Map<number, number>): void {
        for (const at of this.live.values()) {
            at.line = (at.file === path.resolve(file) && lines.get(at.line)) || at.line;
        }
    }

    /** Updates live documents of `file` from the latest results. */
    refresh(file: string, lookup: (line: number) => HurlEntryResult | undefined): void {
        for (const [id, at] of this.live) {
            if (at.file !== path.resolve(file)) {
                continue;
            }
            const r = lookup(at.line);
            const body = r && responseBody(r);
            // A body of another kind would need another language: that is a new document.
            if (body && body.ext === at.ext && body.text !== this.docs.get(id)) {
                this.docs.set(id, body.text);
                this.changed.fire(at.uri);
            }
        }
    }

    provideTextDocumentContent(uri: vscode.Uri): string {
        return this.docs.get(uri.query) ?? '';
    }

    private uri(title: string, id: string, ext: string): vscode.Uri {
        // The extension picks the language; the title is what the tab shows.
        return vscode.Uri.from({ scheme: ResponseDocs.scheme, path: `/${title.replace(/[\\/]/g, '_')}.${ext}`, query: id });
    }

    dispose(): void {
        this.changed.dispose();
    }
}

export const responseDocs = new ResponseDocs();

/** Opens a response body in a read-only editor beside the .hurl file. */
export async function openResponseInEditor(uri: vscode.Uri, viewColumn: vscode.ViewColumn): Promise<vscode.TextEditor> {
    const doc = await vscode.workspace.openTextDocument(uri);
    return vscode.window.showTextDocument(doc, { viewColumn, preview: true });
}
