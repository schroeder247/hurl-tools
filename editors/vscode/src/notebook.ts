import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { perLine } from './assertText';
import { joinCells, parseEntries, splitCells } from './model';
import { bodyKind, formatBytes } from './responseBody';
import { HurlCall, ResultStore, runHurl } from './run';
import { ToolCommand } from './server';

export const NOTEBOOK_TYPE = 'hurl-notebook';

class HurlNotebookSerializer implements vscode.NotebookSerializer {
    deserializeNotebook(content: Uint8Array): vscode.NotebookData {
        const { cells, trailingNewline, eol } = splitCells(Buffer.from(content).toString('utf8'));
        const data = new vscode.NotebookData(cells.map((c) => new vscode.NotebookCellData(vscode.NotebookCellKind.Code, c, 'hurl')));
        data.metadata = { trailingNewline, eol };
        return data;
    }

    serializeNotebook(data: vscode.NotebookData): Uint8Array {
        const text = joinCells(data.cells.map((c) => c.value), data.metadata?.trailingNewline !== false, data.metadata?.eol === '\r\n' ? '\r\n' : '\n');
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
        const entry = parseEntries(cell.document.getText())[0];
        if (!entry) {
            await exec.replaceOutput([]);
            exec.end(true, Date.now());
            return;
        }
        const line1 = offset + entry.line + 1;

        // Run the saved file when it matches the notebook, else a sibling temp file so
        // relative paths (file bodies, certificates) still resolve.
        const file = nb.uri.fsPath;
        let target = file;
        if (nb.isDirty) {
            target = path.join(path.dirname(file), `.${path.basename(file, '.hurl')}.notebook.hurl`);
            fs.writeFileSync(target, joinCells(all.map((c) => c.document.getText()), true));
        }
        try {
            const result = await runHurl(this.tool(), target, { toLine: line1, profile: this.profile(file) }, exec.token);
            if (target === file) {
                this.store.record(result);
            }
            const r = result.files[0]?.entries.find((e) => e.line === line1);
            const outputs: vscode.NotebookCellOutput[] = [];
            if (!r) {
                outputs.push(new vscode.NotebookCellOutput([vscode.NotebookCellOutputItem.stderr(result.stderr || 'Entry did not run')]));
                await exec.replaceOutput(outputs);
                exec.end(false, Date.now());
                return;
            }
            const res = r.calls.at(-1)?.response;
            const failed = r.asserts.filter((a) => !a.success);
            const checked = perLine(r.asserts);
            const summary = `**${res?.status ?? 'no response'}** · ${r.time} ms · ${checked.filter((a) => a.success).length}/${checked.length} asserts passed`
                + (r.captures.length ? ` · captured ${r.captures.map((c) => `\`${c.name}\``).join(', ')}` : '');
            outputs.push(new vscode.NotebookCellOutput([vscode.NotebookCellOutputItem.text(summary, 'text/markdown')]));
            if (failed.length) {
                outputs.push(new vscode.NotebookCellOutput([vscode.NotebookCellOutputItem.stderr(failed.map((a) => `line ${a.line}: ${a.message ?? 'assert failed'}`).join('\n'))]));
            }
            const body = res && bodyOutput(res);
            if (body) {
                outputs.push(new vscode.NotebookCellOutput([body]));
            }
            await exec.replaceOutput(outputs);
            exec.end(failed.length === 0 && !!res, Date.now());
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
            return vscode.NotebookCellOutputItem.json(JSON.parse(text));
        }
    } catch {
        // Not valid JSON: show it as text.
    }
    if (type === 'image/svg+xml') {
        return vscode.NotebookCellOutputItem.text(text, 'image/svg+xml');
    }
    return vscode.NotebookCellOutputItem.text(text, kind === 'html' ? 'text/html' : 'text/plain');
}
