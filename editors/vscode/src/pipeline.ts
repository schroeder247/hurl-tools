import * as path from 'path';
import * as vscode from 'vscode';
import { buildPipeline, parseEntries, Pipeline, pipelineToMermaid } from './model';
import { ResultStore } from './run';
import { hurlColumn } from './response';

/**
 * Pipeline view: a graph of a file's entries in run order, with an edge wherever a
 * captured variable is used later, and external inputs (.env, profiles, secrets) on the
 * left. It updates as you type and colours nodes by their last result.
 */
export class PipelinePanel {
    private static current: PipelinePanel | undefined;
    private readonly subs: vscode.Disposable[] = [];

    private constructor(private readonly panel: vscode.WebviewPanel, private doc: vscode.TextDocument, private readonly store: ResultStore) {
        panel.onDidDispose(() => {
            this.subs.forEach((s) => s.dispose());
            PipelinePanel.current = undefined;
        });
        panel.webview.onDidReceiveMessage(async (m: { type: string; line?: number }) => {
            if (m.type === 'reveal' && m.line !== undefined) {
                const ed = await vscode.window.showTextDocument(this.doc, { viewColumn: vscode.ViewColumn.One });
                const pos = new vscode.Position(m.line, 0);
                ed.selection = new vscode.Selection(pos, pos);
                ed.revealRange(new vscode.Range(pos, pos), vscode.TextEditorRevealType.InCenter);
            } else if (m.type === 'mermaid') {
                await vscode.commands.executeCommand('hurl.copyPipelineMermaid', this.doc.uri);
            }
        });
        this.subs.push(
            vscode.workspace.onDidChangeTextDocument((e) => e.document === this.doc && this.render()),
            vscode.window.onDidChangeActiveTextEditor((e) => {
                if (e?.document.languageId === 'hurl' && e.document !== this.doc) {
                    this.doc = e.document;
                    this.render();
                }
            }),
            store.onDidChange((file) => path.resolve(file) === path.resolve(this.doc.uri.fsPath) && this.render())
        );
        this.render();
    }

    static show(doc: vscode.TextDocument, store: ResultStore): void {
        if (PipelinePanel.current) {
            PipelinePanel.current.doc = doc;
            PipelinePanel.current.render();
            PipelinePanel.current.panel.reveal(undefined, true);
            return;
        }
        const panel = vscode.window.createWebviewPanel('hurl.pipeline', 'Hurl Pipeline', { viewColumn: hurlColumn(), preserveFocus: true }, { enableScripts: true });
        panel.iconPath = new vscode.ThemeIcon('type-hierarchy');
        PipelinePanel.current = new PipelinePanel(panel, doc, store);
    }

    private render(): void {
        const pipeline = buildPipeline(parseEntries(this.doc.getText()));
        const results = this.store.forFile(this.doc.uri.fsPath);
        const state = new Map<number, 'ok' | 'ko'>();
        for (const n of pipeline.nodes) {
            const r = results?.get(n.line + 1);
            if (r) {
                const ok = r.calls.length > 0 && r.asserts.every((a) => a.success);
                state.set(n.index, ok ? 'ok' : 'ko');
            }
        }
        this.panel.title = `Pipeline: ${path.basename(this.doc.uri.fsPath)}`;
        this.panel.webview.html = renderPipeline(pipeline, state);
    }
}

const esc = (s: string | undefined) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

export function renderPipeline(p: Pipeline, state: Map<number, 'ok' | 'ko'>): string {
    const nodeW = 300, nodeH = 40, gapY = 28, top = 56, left = 200, inputW = 150;
    const y = (i: number) => top + i * (nodeH + gapY);
    const idx = new Map(p.nodes.map((n, i) => [n.index, i]));
    const height = Math.max(y(p.nodes.length) + 24, 140);
    const width = left + nodeW + 40 + 24 * Math.max(p.edges.length, 1) + 120;
    const nonce = Math.random().toString(36).slice(2);

    const parts: string[] = [];
    // Run order: a quiet spine between consecutive entries.
    for (let i = 1; i < p.nodes.length; i++) {
        parts.push(`<line class="spine" x1="${left + nodeW / 2}" y1="${y(i - 1) + nodeH}" x2="${left + nodeW / 2}" y2="${y(i)}" marker-end="url(#a)"/>`);
    }
    // Data flow: elbows on the right, one lane per edge, labelled with the variable.
    p.edges.forEach((e, k) => {
        const a = idx.get(e.from)!, b = idx.get(e.to)!;
        const x0 = left + nodeW, lane = x0 + 24 + 24 * k;
        const y0 = y(a) + nodeH / 2 + 6, y1 = y(b) + nodeH / 2 - 6;
        parts.push(`<path class="flow" d="M${x0} ${y0} H${lane} V${y1} H${x0 + 4}" marker-end="url(#f)"/>`);
        parts.push(`<text class="var" x="${lane + 4}" y="${(y0 + y1) / 2}">${esc(e.variable)}</text>`);
    });
    // External inputs on the left, each placed beside its first user.
    const used = new Map<number, number>();
    p.inputs.forEach((inp) => {
        const first = idx.get(inp.usedBy[0])!;
        const slot = used.get(first) ?? 0;
        used.set(first, slot + 1);
        const iy = y(first) + slot * 22 + 2;
        parts.push(`<g class="input"><rect x="16" y="${iy}" width="${inputW}" height="18" rx="9"/><text x="${16 + inputW / 2}" y="${iy + 13}" text-anchor="middle">${esc(inp.name)}</text></g>`);
        for (const u of inp.usedBy) {
            const ui = idx.get(u)!;
            parts.push(`<path class="in" d="M${16 + inputW} ${iy + 9} C${left - 20} ${iy + 9}, ${left - 20} ${y(ui) + nodeH / 2}, ${left} ${y(ui) + nodeH / 2}" marker-end="url(#i)"/>`);
        }
    });
    for (const n of p.nodes) {
        const i = idx.get(n.index)!;
        const cls = state.get(n.index) ?? '';
        const caps = n.captures.length ? `captures ${n.captures.join(', ')}` : '';
        parts.push(`<g class="node ${cls}" data-line="${n.line}"><rect x="${left}" y="${y(i)}" width="${nodeW}" height="${nodeH}" rx="6"/>
<text class="name" x="${left + 12}" y="${y(i) + 17}">${n.index}. ${esc(n.label.length > 38 ? n.label.slice(0, 37) + '…' : n.label)}</text>
<text class="caps" x="${left + 12}" y="${y(i) + 32}">${esc(caps)}</text></g>`);
    }

    return `<!DOCTYPE html><html><head><meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-${nonce}';">
<style>
body{font-family:var(--vscode-font-family);color:var(--vscode-foreground);padding:8px 12px}
.bar{display:flex;gap:12px;align-items:center;margin-bottom:4px}.muted{opacity:.7}
button{background:var(--vscode-button-secondaryBackground);color:var(--vscode-button-secondaryForeground);border:none;padding:4px 10px;border-radius:2px;cursor:pointer}
svg{font-size:12px}
.node rect{fill:var(--vscode-editor-background);stroke:var(--vscode-panel-border);stroke-width:1.25}
.node.ok rect{stroke:var(--vscode-testing-iconPassed);stroke-width:2}.node.ko rect{stroke:var(--vscode-testing-iconFailed);stroke-width:2}
.node{cursor:pointer}.node:hover rect{fill:var(--vscode-list-hoverBackground)}
.name{fill:var(--vscode-foreground);font-weight:600;font-family:var(--vscode-editor-font-family)}.caps{fill:var(--vscode-descriptionForeground);font-size:11px}
.spine{stroke:var(--vscode-panel-border);stroke-dasharray:3 3}
.flow{fill:none;stroke:var(--vscode-charts-blue);stroke-width:1.5}.var{fill:var(--vscode-charts-blue);font-size:11px}
.input rect{fill:none;stroke:var(--vscode-charts-purple)}.input text{fill:var(--vscode-charts-purple);font-size:11px}
.in{fill:none;stroke:var(--vscode-charts-purple);stroke-opacity:.6}
</style></head><body>
<div class="bar"><b>${plural(p.nodes.length, 'request')}</b><span class="muted">${plural(p.edges.length, 'captured value')} ${p.edges.length === 1 ? 'flows' : 'flow'} forward, ${plural(p.inputs.length, 'external input')}</span><button id="m">Copy as Mermaid</button></div>
${p.nodes.length === 0 ? '<p class="muted">No requests in this file.</p>' : `<svg viewBox="0 0 ${width} ${height}" width="${width}" style="max-width:100%;height:auto" role="img" aria-label="Pipeline of ${plural(p.nodes.length, 'request')}">
<defs>
<marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-panel-border)"/></marker>
<marker id="f" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-charts-blue)"/></marker>
<marker id="i" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-charts-purple)"/></marker>
</defs>${parts.join('\n')}</svg>`}
<script nonce="${nonce}">
const vscode = acquireVsCodeApi();
document.querySelectorAll('.node').forEach(n => n.addEventListener('click', () => vscode.postMessage({type:'reveal', line:Number(n.dataset.line)})));
document.getElementById('m').onclick = () => vscode.postMessage({type:'mermaid'});
</script></body></html>`;
}

export { pipelineToMermaid };

function plural(n: number, word: string): string {
    return `${n} ${word}${n === 1 ? '' : 's'}`;
}
