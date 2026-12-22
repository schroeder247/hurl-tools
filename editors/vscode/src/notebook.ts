import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { perLine } from './assertText';
import { parseJson } from './json';
import { commentLines, joinCells, parseEntries, splitCells } from './model';
import { bodyKind, formatBytes } from './responseBody';
import { HurlCall, entryFailed, HurlEntryResult, ResultStore, runHurl } from './run';
import { ToolCommand } from './server';

export const NOTEBOOK_TYPE = 'hurl-notebook';

/** A cell as it is in the .hurl file, where Markdown is a comment. */
function fileText(kind: vscode.NotebookCellKind, text: string): string {
    return kind === vscode.NotebookCellKind.Markup ? commentLines(text) : text;
}

class HurlNotebookSerializer implements vscode.NotebookSerializer {
    deserializeNotebook(content: Uint8Array): vscode.NotebookData {
        const { cells, trailingNewline, eol } = splitCells(Buffer.from(content).toString('utf8'));
        const data = new vscode.NotebookData(cells.map((c) => new vscode.NotebookCellData(vscode.NotebookCellKind.Code, c, 'hurl')));
        data.metadata = { trailingNewline, eol };
        return data;
    }

    serializeNotebook(data: vscode.NotebookData): Uint8Array {
        const text = joinCells(data.cells.map((c) => fileText(c.kind, c.value)), data.metadata?.trailingNewline !== false, data.metadata?.eol === '\r\n' ? '\r\n' : '\n');
        return Buffer.from(text, 'utf8');
    }
}

/** Runs cells through hurl-tools: a cell runs every entry up to its own, so captures flow. */
class HurlNotebookController implements vscode.Disposable {
    private readonly controller: vscode.NotebookController;

    constructor(private readonly tool: () => ToolCommand, private readonly store: ResultStore, private readonly profile: (file: string) => string | undefined) {
        this.controller = vscode.notebooks.createNotebookController('hurl-notebook-runner', NOTEBOOK_TYPE, 'Hurl');
        this.controller.supportedLanguages = ['hurl'];
        this.controller.supportsExecutionOrder = true;
        this.controller.executeHandler = (cells, nb) => this.execute(cells, nb);
    }

    private order = 0;

    private async execute(cells: vscode.NotebookCell[], nb: vscode.NotebookDocument): Promise<void> {
        for (const cell of cells) {
            await this.runCell(cell, nb);
        }
    }

    private async runCell(cell: vscode.NotebookCell, nb: vscode.NotebookDocument): Promise<void> {
        const exec = this.controller.createNotebookCellExecution(cell);
        exec.executionOrder = ++this.order;
        exec.start(Date.now());

        const all = nb.getCells();
        let offset = 0;
        for (const c of all) {
            if (c.index === cell.index) {
                break;
            }
            offset += c.document.lineCount;
        }
        const lines = parseEntries(cell.document.getText()).map((e) => offset + e.line + 1);
        if (!lines.length) {
            await exec.replaceOutput([]);
            exec.end(true, Date.now());
            return;
        }

        // Run the saved file when it matches the notebook, else a sibling temp file so
        // relative paths (file bodies, certificates) still resolve.
        const file = nb.uri.fsPath;
        let target = file;
        if (nb.isDirty) {
            target = path.join(path.dirname(file), `.${path.basename(file, '.hurl')}.notebook.hurl`);
            fs.writeFileSync(target, joinCells(all.map((c) => fileText(c.kind, c.document.getText())), true));
        }
        try {
            const result = await runHurl(this.tool(), target, { toLine: lines[lines.length - 1], profile: this.profile(file) }, exec.token);
            if (result.cancelled) {
                exec.end(undefined, Date.now());
                return;
            }
            if (target === file) {
                this.store.record(result);
            }
            const ran = (result.files[0]?.entries ?? []).filter((e) => lines.includes(e.line));
            const outputs = ran.flatMap((r) => entryOutputs(r));
            if (ran.length < lines.length) {
                // An earlier request failed, or the file has an error.
                const why = result.stderr || (ran.length ? 'The requests after this one did not run' : 'The request did not run');
                outputs.push(new vscode.NotebookCellOutput([vscode.NotebookCellOutputItem.stderr(why)]));
            }
            await exec.replaceOutput(outputs);
            exec.end(ran.length === lines.length && !ran.some(entryFailed), Date.now());
        } catch (e) {
            await exec.replaceOutput([new vscode.NotebookCellOutput([vscode.NotebookCellOutputItem.error(e instanceof Error ? e : new Error(String(e)))])]);
            exec.end(false, Date.now());
        } finally {
            if (target !== file) {
                fs.rmSync(target, { force: true });
            }
        }
    }

    dispose(): void {
        this.controller.dispose();
    }
}

export function registerNotebook(tool: () => ToolCommand, store: ResultStore, profile: (file: string) => string | undefined): vscode.Disposable[] {
    return [
        vscode.workspace.registerNotebookSerializer(NOTEBOOK_TYPE, new HurlNotebookSerializer(), { transientOutputs: true }),
        new HurlNotebookController(tool, store, profile)
    ];
}

/** What one request shows under its cell: a summary, failed asserts and the body. */
function entryOutputs(r: HurlEntryResult): vscode.NotebookCellOutput[] {
    const res = r.calls.at(-1)?.response;
    const failed = r.asserts.filter((a) => !a.success);
    const checked = perLine(r.asserts);
    const summary = `**${r.skipped ? 'skipped' : res?.status ?? 'no response'}** · ${r.time} ms · ${checked.filter((a) => a.success).length}/${checked.length} asserts passed`
        + (r.captures.length ? ` · captured ${r.captures.map((c) => `\`${c.name}\``).join(', ')}` : '');
    const outputs = [new vscode.NotebookCellOutput([vscode.NotebookCellOutputItem.text(summary, 'text/markdown')])];
    if (failed.length) {
        outputs.push(new vscode.NotebookCellOutput([vscode.NotebookCellOutputItem.stderr(failed.map((a) => `line ${a.line}: ${a.message ?? 'assert failed'}`).join('\n'))]));
    }
    const body = res && bodyOutput(res);
    if (body) {
        outputs.push(new vscode.NotebookCellOutput([body]));
    }
    return outputs;
}

/** A notebook output for a response body: JSON, HTML, images and SVG render; XML and text show as text. */
function bodyOutput(res: HurlCall['response']): vscode.NotebookCellOutputItem | undefined {
    const type = (res.headers.find((h) => h.name.toLowerCase() === 'content-type')?.value ?? '').split(';')[0].trim().toLowerCase();
    if (res.bodyBase64 !== undefined) {
        const bytes = Buffer.from(res.bodyBase64, 'base64');
        // Notebooks render these image types natively.
        if (['image/png', 'image/jpeg', 'image/gif', 'image/webp', 'image/bmp'].includes(type)) {
            return new vscode.NotebookCellOutputItem(bytes, type);
        }
        return vscode.NotebookCellOutputItem.text(`(binary body, ${formatBytes(bytes.length)}${type ? `, ${type}` : ''})`, 'text/plain');
    }
    const text = res.bodyText ?? '';
    if (text === '') {
        return undefined;
    }
    const kind = bodyKind(type, text);
    try {
        if (kind === 'json') {
            return vscode.NotebookCellOutputItem.text(JSON.stringify(parseJson(text), null, 2), 'application/json');
        }
    } catch {
        // Not valid JSON: show it as text.
    }
    if (type === 'image/svg+xml') {
        return vscode.NotebookCellOutputItem.text(text, 'image/svg+xml');
    }
    return vscode.NotebookCellOutputItem.text(text, kind === 'html' ? 'text/html' : 'text/plain');
}
