import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { buildDataFlow, DataFlow, FlowResult, VariableSource } from './dataFlow';
import { pipelineToMermaid } from './model';
import { readSettings } from './project';
import { hurlColumn } from './response';
import { projectRoot, ResultStore } from './run';

/**
 * Pipeline view: a file's requests in run order and the data between them. Blue edges are
 * captured values, green ones values set by script hooks, orange ones cookies; inputs
 * from outside the file (.env, settings, profiles, secrets) sit on the left with where
 * they are defined. It updates as you type and colours nodes by their last result.
 * Click a request, an edge or an input to go to the line that defines it.
 */
export class PipelinePanel {
    private static current: PipelinePanel | undefined;
    private readonly subs: vscode.Disposable[] = [];

    private constructor(private readonly panel: vscode.WebviewPanel, private doc: vscode.TextDocument, private readonly store: ResultStore) {
        panel.onDidDispose(() => {
            this.subs.forEach((s) => s.dispose());
            PipelinePanel.current = undefined;
        });
        panel.webview.onDidReceiveMessage(async (m: { type: string; line?: number; file?: string }) => {
            if (m.type === 'reveal' && m.line !== undefined) {
                const target = m.file ? await vscode.workspace.openTextDocument(m.file) : this.doc;
                const ed = await vscode.window.showTextDocument(target, { viewColumn: vscode.ViewColumn.One });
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
        const file = this.doc.uri.fsPath;
        const flow = dataFlowOf(this.doc.getText(), file, this.store);
        const results = this.store.forFile(file);
        const state = new Map<number, 'ok' | 'ko'>();
        for (const n of flow.nodes) {
            const r = results?.get(n.line + 1);
            if (r) {
                const ok = r.calls.length > 0 && r.asserts.every((a) => a.success);
                state.set(n.index, ok ? 'ok' : 'ko');
            }
        }
        this.panel.title = `Pipeline: ${path.basename(file)}`;
        this.panel.webview.html = renderPipeline(flow, state);
    }
}

/** The data flow of a .hurl file, with its project's variable sources, hook scripts and last results. */
export function dataFlowOf(text: string, file: string, store?: ResultStore): DataFlow {
    const root = projectRoot(file);
    const scriptText = (name: string) => {
        for (const p of [path.join(root, '.hurl', 'scripts', name), path.join(root, '.hurl', name), path.resolve(path.dirname(file), name)]) {
            try {
                return fs.readFileSync(p, 'utf8');
            } catch {
                // Next place.
            }
        }
        return undefined;
    };
    const results = store?.forFile(file);
    return buildDataFlow(text, scriptText, variableSources(root), (line1) => results?.get(line1) as unknown as FlowResult | undefined);
}

/** Where each variable of a project is defined, in the order Hurl's runner applies them (first wins). */
export function variableSources(root: string): (name: string) => VariableSource | undefined {
    const dir = path.join(root, '.hurl');
    const found = new Map<string, VariableSource>();
    const add = (name: string, where: VariableSource) => {
        if (!found.has(name)) {
            found.set(name, where);
        }
    };
    for (const n of readSettings(root).requiredSecrets) {
        add(n, { source: 'secret' });
    }
    const settingsFile = path.join(dir, 'settings.json');
    let settingsText = '';
    try {
        settingsText = fs.readFileSync(settingsFile, 'utf8');
    } catch {
        // No settings.
    }
    const lineOf = (text: string, key: string) => {
        const i = text.search(new RegExp(`"${key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}"\\s*:`));
        return i < 0 ? undefined : text.slice(0, i).split('\n').length - 1;
    };
    try {
        const json = JSON.parse(settingsText.replace(/^\s*\/\/.*$/gm, '')) as {
            variables?: { inline?: Record<string, unknown> };
            profiles?: Record<string, { variables?: Record<string, unknown> }>;
        };
        for (const n of Object.keys(json.variables?.inline ?? {})) {
            add(n, { source: 'settings', file: settingsFile, line: lineOf(settingsText, n) });
        }
        const dotenv = (name: string) => {
            const f = path.join(dir, name);
            try {
                fs.readFileSync(f, 'utf8').split(/\r?\n/).forEach((l, i) => {
                    const m = /^\s*(?:export\s+)?([A-Za-z_][\w.-]*)\s*=/.exec(l);
                    if (m) {
                        add(m[1], { source: name, file: f, line: i });
                    }
                });
            } catch {
                // Missing layer.
            }
        };
        dotenv('.env.local');
        dotenv('.env');
        for (const [p, v] of Object.entries(json.profiles ?? {})) {
            for (const n of Object.keys(v.variables ?? {})) {
                add(n, { source: `profile ${p}`, file: settingsFile, line: lineOf(settingsText, n) });
            }
            dotenv(`.env.${p}`);
        }
        dotenv('.env.cache');
    } catch {
        // Invalid settings: dotenv layers only.
        ['.env.local', '.env', '.env.cache'].forEach((n) => {
            try {
                fs.readFileSync(path.join(dir, n), 'utf8').split(/\r?\n/).forEach((l, i) => {
                    const m = /^\s*([A-Za-z_][\w.-]*)\s*=/.exec(l);
                    if (m) {
                        add(m[1], { source: n, file: path.join(dir, n), line: i });
                    }
                });
            } catch {
                // Missing.
            }
        });
    }
    for (const k of Object.keys(process.env)) {
        if (k.startsWith('HURL_SECRET_')) {
            add(k.slice('HURL_SECRET_'.length), { source: 'secret' });
        } else if (k.startsWith('HURL_')) {
            add(k.slice(5), { source: 'HURL_ env' });
        }
    }
    return (name) => found.get(name);
}

const esc = (s: string | undefined) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

export function renderPipeline(p: DataFlow, state: Map<number, 'ok' | 'ko'>): string {
    const nodeW = 320, nodeH = 56, gapY = 30, top = 56, left = 230, inputW = 180;
    const y = (i: number) => top + i * (nodeH + gapY);
    const idx = new Map(p.nodes.map((n, i) => [n.index, i]));
    const height = Math.max(y(p.nodes.length) + 24, 140);
    const width = left + nodeW + 40 + 24 * Math.max(p.edges.length, 1) + 140;
    const nonce = Math.random().toString(36).slice(2);
    const short = (s: string, n: number) => (s.length > n ? s.slice(0, n - 1) + '…' : s);

    const parts: string[] = [];
    // Run order: a quiet spine between consecutive entries.
    for (let i = 1; i < p.nodes.length; i++) {
        parts.push(`<line class="spine" x1="${left + nodeW / 2}" y1="${y(i - 1) + nodeH}" x2="${left + nodeW / 2}" y2="${y(i)}" marker-end="url(#a)"/>`);
    }
    // Data between requests: elbows on the right, one lane per edge, coloured by kind.
    p.edges.forEach((e, k) => {
        const a = idx.get(e.from)!, b = idx.get(e.to)!;
        const x0 = left + nodeW, lane = x0 + 24 + 24 * k;
        const y0 = y(a) + nodeH / 2 + 6, y1 = y(b) + nodeH / 2 - 6;
        const what = e.kind === 'cookie' ? `cookie ${e.variable}` : e.variable;
        const how = e.kind === 'capture' ? 'captured by' : e.kind === 'hook' ? 'set by a script hook of' : 'set by the response of';
        const tip = `${what}: ${how} request ${e.from}, used by request ${e.to}`;
        const at = e.line !== undefined ? ` data-line="${e.line}"` : '';
        parts.push(`<g class="edge ${e.kind}"${at}><title>${esc(tip)}</title><path class="flow" d="M${x0} ${y0} H${lane} V${y1} H${x0 + 4}" marker-end="url(#${e.kind})"/>
<text class="var" x="${lane + 4}" y="${(y0 + y1) / 2}">${esc(short(what, 22))}</text></g>`);
    });
    // Inputs from outside the file, each beside its first user, labelled with where they live.
    const used = new Map<number, number>();
    p.inputs.forEach((inp) => {
        const first = idx.get(inp.usedBy[0])!;
        const slot = used.get(first) ?? 0;
        used.set(first, slot + 1);
        const iy = y(first) + slot * 22 + 2;
        const where = inp.where?.source ?? 'not defined';
        const cls = inp.where ? '' : ' missing';
        const at = inp.where?.file !== undefined && inp.where.line !== undefined ? ` data-file="${esc(inp.where.file)}" data-line="${inp.where.line}"` : '';
        parts.push(`<g class="input${cls}"${at}><title>${esc(`{{${inp.name}}} from ${where}${inp.where?.file ? ` (${inp.where.file})` : ''}`)}</title><rect x="12" y="${iy}" width="${inputW}" height="18" rx="9"/><text x="${12 + inputW / 2}" y="${iy + 13}" text-anchor="middle">${esc(short(inp.name, 16))} · ${esc(short(where, 12))}</text></g>`);
        for (const u of inp.usedBy) {
            const ui = idx.get(u)!;
            parts.push(`<path class="in${cls}" d="M${12 + inputW} ${iy + 9} C${left - 20} ${iy + 9}, ${left - 20} ${y(ui) + nodeH / 2}, ${left} ${y(ui) + nodeH / 2}" marker-end="url(#i)"/>`);
        }
    });
    for (const n of p.nodes) {
        const i = idx.get(n.index)!;
        const cls = state.get(n.index) ?? '';
        const writes = [...n.captures, ...n.hooks.flatMap((h) => h.writes)];
        const io = [
            n.reads.length ? `reads ${n.reads.join(', ')}` : '',
            writes.length ? `sets ${writes.join(', ')}` : '',
            n.cookiesSet.length ? `cookie ← ${n.cookiesSet.join(', ')}` : '',
            n.cookiesSent.length ? `cookie → ${n.cookiesSent.join(', ')}` : ''
        ].filter(Boolean).join(' · ');
        const hooks = n.hooks.map((h) => `@${h.phase} ${h.script}${h.runs.length ? ` → runs ${h.runs.join(', ')}` : ''}`).join('  ');
        const tip = [
            `${n.index}. ${n.label}`,
            ...Object.entries(n.values).map(([k, v]) => `${k} = ${short(v, 80)}`),
            ...n.hooks.map((h) => `@${h.phase} ${h.script}${h.writes.length ? `: sets ${h.writes.join(', ')}` : ''}${h.reads.length ? `; reads ${h.reads.join(', ')}` : ''}${h.runs.length ? `; runs ${h.runs.join(', ')}` : ''}`)
        ].join('\n');
        parts.push(`<g class="node ${cls}" data-line="${n.line}"><title>${esc(tip)}</title><rect x="${left}" y="${y(i)}" width="${nodeW}" height="${nodeH}" rx="6"/>
<text class="name" x="${left + 12}" y="${y(i) + 17}">${n.index}. ${esc(short(n.label, 40))}</text>
<text class="caps" x="${left + 12}" y="${y(i) + 32}">${esc(short(io, 56))}</text>
<text class="hooks" x="${left + 12}" y="${y(i) + 47}">${esc(short(hooks, 56))}</text></g>`);
    }
    const kinds = (k: string) => p.edges.filter((e) => e.kind === k).length;
    // Every value a hook sets counts, not only those a later request reads.
    const hookValues = new Set(p.nodes.flatMap((n) => n.hooks.flatMap((h) => h.writes))).size;
    const calls = new Set(p.nodes.flatMap((n) => n.hooks.flatMap((h) => h.runs))).size;
    const missing = p.inputs.filter((i) => !i.where).length;

    return `<!DOCTYPE html><html><head><meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-${nonce}';">
<style>
body{font-family:var(--vscode-font-family);color:var(--vscode-foreground);padding:8px 12px}
.bar{display:flex;gap:12px;align-items:center;margin-bottom:4px;flex-wrap:wrap}.muted{opacity:.7}
.key{display:inline-flex;align-items:center;gap:4px;font-size:11px}.sw{width:14px;height:3px;display:inline-block}
button{background:var(--vscode-button-secondaryBackground);color:var(--vscode-button-secondaryForeground);border:none;padding:4px 10px;border-radius:2px;cursor:pointer}
svg{font-size:12px}
.node rect{fill:var(--vscode-editor-background);stroke:var(--vscode-panel-border);stroke-width:1.25}
.node.ok rect{stroke:var(--vscode-testing-iconPassed);stroke-width:2}.node.ko rect{stroke:var(--vscode-testing-iconFailed);stroke-width:2}
.node,.edge[data-line],.input[data-line]{cursor:pointer}.node:hover rect{fill:var(--vscode-list-hoverBackground)}
.name{fill:var(--vscode-foreground);font-weight:600;font-family:var(--vscode-editor-font-family)}.caps,.hooks{fill:var(--vscode-descriptionForeground);font-size:11px}.hooks{fill:var(--vscode-charts-green)}
.spine{stroke:var(--vscode-panel-border);stroke-dasharray:3 3}
.flow{fill:none;stroke-width:1.5}.edge:hover .flow{stroke-width:3}
.capture .flow{stroke:var(--vscode-charts-blue)}.capture .var{fill:var(--vscode-charts-blue)}
.hook .flow{stroke:var(--vscode-charts-green)}.hook .var{fill:var(--vscode-charts-green)}
.cookie .flow{stroke:var(--vscode-charts-orange);stroke-dasharray:5 3}.cookie .var{fill:var(--vscode-charts-orange)}
.var{font-size:11px}
.input rect{fill:none;stroke:var(--vscode-charts-purple)}.input text{fill:var(--vscode-charts-purple);font-size:11px}
.input.missing rect{stroke:var(--vscode-editorWarning-foreground);stroke-dasharray:3 2}.input.missing text{fill:var(--vscode-editorWarning-foreground)}
.in{fill:none;stroke:var(--vscode-charts-purple);stroke-opacity:.6}.in.missing{stroke:var(--vscode-editorWarning-foreground)}
</style></head><body>
<div class="bar"><b>${plural(p.nodes.length, 'request')}</b>
<span class="key"><span class="sw" style="background:var(--vscode-charts-blue)"></span>${plural(kinds('capture'), 'capture')}</span>
<span class="key"><span class="sw" style="background:var(--vscode-charts-green)"></span>${plural(hookValues, 'hook value')}${calls ? `, ${plural(calls, 'called file')}` : ''}</span>
<span class="key"><span class="sw" style="background:var(--vscode-charts-orange)"></span>${plural(kinds('cookie'), 'cookie')}</span>
<span class="key"><span class="sw" style="background:var(--vscode-charts-purple)"></span>${plural(p.inputs.length, 'input')}${missing ? `, ${missing} not defined` : ''}</span>
<button id="m">Copy as Mermaid</button></div>
${p.nodes.length === 0 ? '<p class="muted">No requests in this file.</p>' : `<svg viewBox="0 0 ${width} ${height}" width="${width}" style="max-width:100%;height:auto" role="img" aria-label="Pipeline of ${plural(p.nodes.length, 'request')}">
<defs>
<marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-panel-border)"/></marker>
<marker id="capture" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-charts-blue)"/></marker>
<marker id="hook" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-charts-green)"/></marker>
<marker id="cookie" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-charts-orange)"/></marker>
<marker id="i" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-charts-purple)"/></marker>
</defs>${parts.join('\n')}</svg>`}
<script nonce="${nonce}">
const vscode = acquireVsCodeApi();
document.querySelectorAll('[data-line]').forEach(n => n.addEventListener('click', (ev) => { ev.stopPropagation(); vscode.postMessage({type:'reveal', line:Number(n.dataset.line), file:n.dataset.file}); }));
document.getElementById('m').onclick = () => vscode.postMessage({type:'mermaid'});
</script></body></html>`;
}

export { pipelineToMermaid };

function plural(n: number, word: string): string {
    return `${n} ${word}${n === 1 ? '' : 's'}`;
}
