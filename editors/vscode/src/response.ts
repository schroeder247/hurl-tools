import * as path from 'path';
import * as vscode from 'vscode';
import * as fs from 'fs';
import { assertRows } from './assertText';
import { HurlEntryResult } from './run';

/**
 * The editor group for Hurl's panels (responses, pipeline, response diffs): the group that
 * already shows one, else beside the active editor. Reusing it keeps the .hurl editor wide
 * instead of adding a column per panel.
 */
export function hurlColumn(): vscode.ViewColumn {
    for (const g of vscode.window.tabGroups.all) {
        if (g.tabs.some((t) => (t.input instanceof vscode.TabInputWebview && /hurl\.(response|pipeline)$/.test(t.input.viewType))
            || (t.input instanceof vscode.TabInputTextDiff && t.input.modified.scheme === 'hurl-response'))) {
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
        panel.webview.onDidReceiveMessage((m: { type: string; line?: number }) => {
            if (m.type === 'pin') {
                this.pin();
            } else if (m.type === 'unpin') {
                this.unpin();
            } else if (m.type === 'reveal' && m.line) {
                void revealLine(this.source.file, m.line);
            } else if (m.type === 'showLog') {
                void vscode.commands.executeCommand('hurl.showLog');
            } else if (m.type === 'copyCurl') {
                void vscode.env.clipboard.writeText(this.source.result.curl_cmd);
                void vscode.window.setStatusBarMessage('Copied cURL command', 2000);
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
            { enableScripts: true, retainContextWhenHidden: true }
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

    /** Refreshes every open panel showing an entry of `file` from `lookup`. */
    static refresh(file: string, lookup: (line: number) => HurlEntryResult | undefined): void {
        for (const p of ResponsePanel.all) {
            if (!p.pinned && path.resolve(p.source.file) === path.resolve(file)) {
                const r = lookup(p.source.line);
                if (r) {
                    p.source = { ...p.source, result: r };
                    p.render();
                }
            }
        }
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
        this.panel.webview.html = renderHtml(this.panel.webview, this.source, this.pinned);
    }
}

async function revealLine(file: string, line1: number): Promise<void> {
    const doc = await vscode.workspace.openTextDocument(file);
    const pos = new vscode.Position(Math.max(line1 - 1, 0), 0);
    await vscode.window.showTextDocument(doc, { selection: new vscode.Range(pos, pos), viewColumn: vscode.ViewColumn.One });
}

const esc = (s: string | undefined) =>
    String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&#39;');

function header(headers: { name: string; value: string }[], name: string): string | undefined {
    return headers.find((h) => h.name.toLowerCase() === name.toLowerCase())?.value;
}

/** Context attached to each JSON value, read by the webview/context menu commands. */
function ctx(jsonPath: string, value: unknown): string {
    return esc(JSON.stringify({ webviewSection: 'jsonValue', jsonPath, value: JSON.stringify(value), preventDefaultContextMenuItems: true }));
}

function pathOf(parent: string, key: string | number): string {
    if (typeof key === 'number') {
        return `${parent}[${key}]`;
    }
    return /^[A-Za-z_][A-Za-z0-9_]*$/.test(key) ? `${parent}.${key}` : `${parent}['${key.replace(/'/g, "\\'")}']`;
}

/** Renders JSON as a collapsible tree; every value carries its JSONPath for the context menu. */
function jsonTree(value: unknown, p: string, key?: string): string {
    const label = key !== undefined ? `<span class="k">${esc(key)}</span>: ` : '';
    if (value !== null && typeof value === 'object') {
        const isArr = Array.isArray(value);
        const items = isArr
            ? (value as unknown[]).map((v, i) => `<li>${jsonTree(v, pathOf(p, i), String(i))}</li>`)
            : Object.entries(value as Record<string, unknown>).map(([k, v]) => `<li>${jsonTree(v, pathOf(p, k), JSON.stringify(k))}</li>`);
        const summary = isArr ? `[${(value as unknown[]).length}]` : `{${Object.keys(value as object).length}}`;
        return `<details open data-vscode-context="${ctx(p, value)}"><summary>${label}<span class="t">${summary}</span></summary><ul>${items.join('')}</ul></details>`;
    }
    const cls = value === null ? 'n' : typeof value === 'string' ? 's' : typeof value === 'number' ? 'num' : 'b';
    return `<span class="leaf" data-vscode-context="${ctx(p, value)}">${label}<span class="${cls}">${esc(JSON.stringify(value))}</span></span>`;
}

function bodyHtml(s: ResponseSource): string {
    const res = s.result.calls.at(-1)?.response;
    if (!res) {
        return '<p class="muted">No response.</p>';
    }
    const type = header(res.headers, 'content-type') ?? '';
    if (res.bodyBase64 !== undefined) {
        if (type.startsWith('image/')) {
            return `<img class="img" src="data:${esc(type)};base64,${res.bodyBase64}" alt="Response image">`;
        }
        return `<p class="muted">Binary body, ${Math.round((res.bodyBase64.length * 3) / 4)} bytes.</p>`;
    }
    const text = res.bodyText ?? '';
    if (text === '') {
        return '<p class="muted">Empty body.</p>';
    }
    if (type.includes('json') || /^\s*[[{]/.test(text)) {
        try {
            const value = JSON.parse(text);
            return `<div class="sub"><button data-view="tree" class="on">Tree</button><button data-view="raw">Raw</button></div>
<div class="view tree">${jsonTree(value, '$')}</div><pre class="view raw hidden">${esc(JSON.stringify(value, null, 2))}</pre>`;
        } catch {
            // Fall through to raw text.
        }
    }
    if (type.includes('html')) {
        return `<div class="sub"><button data-view="raw" class="on">Raw</button><button data-view="preview">Preview</button></div>
<pre class="view raw">${esc(text)}</pre><iframe class="view preview hidden" sandbox="" srcdoc="${esc(text)}"></iframe>`;
    }
    return `<pre>${esc(text)}</pre>`;
}

function table(rows: [string, string][]): string {
    if (rows.length === 0) {
        return '<p class="muted">None.</p>';
    }
    return `<table>${rows.map(([k, v]) => `<tr><th>${esc(k)}</th><td>${esc(v)}</td></tr>`).join('')}</table>`;
}

function timingsHtml(s: ResponseSource): string {
    const t = s.result.calls.at(-1)?.timings;
    if (!t) {
        return '<p class="muted">No timings.</p>';
    }
    // Hurl reports cumulative microseconds from the start of the call.
    const us = (k: string) => Number(t[k] ?? 0);
    const phases: [string, number, number][] = [
        ['DNS lookup', 0, us('name_lookup')],
        ['TCP connect', us('name_lookup'), us('connect')],
        ['TLS handshake', us('connect'), us('app_connect') || us('connect')],
        ['Waiting (TTFB)', Math.max(us('pre_transfer'), us('app_connect'), us('connect')), us('start_transfer')],
        ['Download', us('start_transfer'), us('total')]
    ];
    const total = Math.max(us('total'), 1);
    const ms = (v: number) => `${(v / 1000).toFixed(1)} ms`;
    const rows = phases
        .filter(([, a, b]) => b >= a)
        .map(([name, a, b]) => `<tr><th>${name}</th><td class="bar"><span style="margin-left:${(a / total) * 100}%;width:${Math.max(((b - a) / total) * 100, 0.5)}%"></span></td><td class="r">${ms(b - a)}</td></tr>`);
    return `<table class="timings">${rows.join('')}<tr><th>Total</th><td></td><td class="r"><b>${ms(total)}</b></td></tr></table>`;
}

function assertsHtml(s: ResponseSource): string {
    if (s.result.asserts.length === 0) {
        return '<p class="muted">No asserts.</p>';
    }
    let source = '';
    try {
        source = fs.readFileSync(s.file, 'utf8');
    } catch {
        // The file moved or is gone: show line numbers only.
    }
    return `<table>${assertRows(s.result.asserts, source)
        .map((a) => `<tr class="${a.success ? 'ok' : 'ko'}"><th>${a.success ? '✓' : '✗'}</th><td><code>${esc(a.text)}</code>${a.message ? `<pre>${esc(a.message)}</pre>` : ''}</td><td class="r"><a href="#" data-line="${a.line}">line ${a.line}</a></td></tr>`)
        .join('')}</table>`;
}

function renderHtml(webview: vscode.Webview, s: ResponseSource, pinned: boolean): string {
    const call = s.result.calls.at(-1);
    const res = call?.response;
    const nonce = Math.random().toString(36).slice(2) + Date.now().toString(36);
    const failed = s.result.asserts.filter((a) => !a.success).length;
    const status = res
        ? `<span class="status s${String(res.status)[0]}">${res.status}</span> ${esc(res.http_version)}`
        : '<span class="status s5">no response</span>';
    const cookies = (res?.cookies ?? []).map((c) => [String(c.name ?? ''), String(c.value ?? '')] as [string, string]);
    const captures = s.result.captures.map((c) => [c.name, typeof c.value === 'string' ? c.value : JSON.stringify(c.value)] as [string, string]);
    const reqHeaders = (call?.request.headers ?? []).map((h) => [h.name, h.value] as [string, string]);
    const resHeaders = (res?.headers ?? []).map((h) => [h.name, h.value] as [string, string]);
    // On a failure, open on what went wrong instead of the body.
    const firstFailure = s.result.asserts.find((a) => !a.success);
    const startTab = firstFailure ? 'asserts' : 'body';
    const on = (tab: string) => (tab === startTab ? ' class="on"' : '');
    let shortUrl = call?.request.url ?? '';
    try {
        const u = new URL(shortUrl);
        shortUrl = `${u.pathname}${u.search}` || shortUrl;
    } catch {
        // Not absolute: keep it.
    }

    return `<!DOCTYPE html>
<html lang="en"><head><meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data: ${webview.cspSource}; style-src 'unsafe-inline'; script-src 'nonce-${nonce}'; frame-src 'self' data:;">
<style>
body{font-family:var(--vscode-font-family);font-size:var(--vscode-font-size);color:var(--vscode-foreground);padding:0 12px}
header{display:flex;gap:12px;align-items:center;padding:8px 0;border-bottom:1px solid var(--vscode-panel-border)}
header .url{font-family:var(--vscode-editor-font-family);opacity:.8;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;flex:1}
.status{font-weight:600;padding:1px 6px;border-radius:3px}
.s2{background:var(--vscode-testing-iconPassed);color:var(--vscode-editor-background)}
.s3{background:var(--vscode-charts-blue);color:var(--vscode-editor-background)}
.s4,.s5{background:var(--vscode-testing-iconFailed);color:var(--vscode-editor-background)}
nav{display:flex;flex-wrap:wrap;gap:2px;border-bottom:1px solid var(--vscode-panel-border);margin-top:6px}
.banner{margin:8px 0 0;padding:6px 10px;border-left:3px solid var(--vscode-testing-iconFailed);background:var(--vscode-inputValidation-errorBackground,transparent);white-space:pre-wrap;font-family:var(--vscode-editor-font-family)}
.banner a{color:var(--vscode-textLink-foreground);cursor:pointer}
nav button,.sub button,header button,#copyCurl{background:none;border:none;color:var(--vscode-foreground);padding:6px 10px;cursor:pointer;opacity:.75}
nav button.on{opacity:1;border-bottom:2px solid var(--vscode-focusBorder)}
.sub button.on{opacity:1;text-decoration:underline}
header button,#copyCurl{border:1px solid var(--vscode-button-border,transparent);background:var(--vscode-button-secondaryBackground);color:var(--vscode-button-secondaryForeground);border-radius:2px}
section{display:none;padding:8px 0}section.on{display:block}
.hidden{display:none}
pre{font-family:var(--vscode-editor-font-family);font-size:var(--vscode-editor-font-size);white-space:pre-wrap;word-break:break-all;margin:0}
table{border-collapse:collapse;width:100%}th,td{text-align:left;vertical-align:top;padding:3px 8px;border-bottom:1px solid var(--vscode-panel-border)}
th{font-weight:600;white-space:nowrap;width:1%}
.muted{opacity:.7}.r{text-align:right;white-space:nowrap;width:1%}
.bar span{display:block;height:10px;background:var(--vscode-charts-blue);border-radius:2px}
.ok th{color:var(--vscode-testing-iconPassed)}.ko th{color:var(--vscode-testing-iconFailed)}
.tree{font-family:var(--vscode-editor-font-family);font-size:var(--vscode-editor-font-size)}
.tree ul{list-style:none;margin:0;padding-left:16px}.tree summary{cursor:pointer}
.k{color:var(--vscode-symbolIcon-propertyForeground,var(--vscode-foreground))}.s{color:var(--vscode-debugTokenExpression-string)}
.num{color:var(--vscode-debugTokenExpression-number)}.b,.n{color:var(--vscode-debugTokenExpression-boolean)}.t{opacity:.6}
.leaf:hover,summary:hover{background:var(--vscode-list-hoverBackground)}
iframe{width:100%;height:70vh;border:1px solid var(--vscode-panel-border);background:white}
.img{max-width:100%}
</style></head><body>
<header>${status}<span class="url" title="${esc(call?.request.url ?? '')}">${esc(call?.request.method ?? '')} ${esc(shortUrl)}</span>
<span class="muted">${s.result.time} ms</span>${failed ? `<span class="status s4">${failed} failed</span>` : ''}
${pinned ? '<button id="unpin" title="Let the next response replace this one">Unpin</button>' : '<button id="pin" title="Keep this response open in its own tab">Pin</button>'}</header>
${firstFailure ? `<div class="banner">✗ <a data-line="${firstFailure.line}">line ${firstFailure.line}</a>: ${esc(firstFailure.message ?? 'assert failed')}${failed > 1 ? `\n(+${failed - 1} more failed)` : ''}</div>` : ''}
${!res ? '<div class="banner">✗ No response. <a id="showLog">Show the log</a> for Hurl\'s error.</div>' : ''}
<nav>
<button data-tab="body"${on('body')}>Body</button><button data-tab="headers">Headers (${resHeaders.length})</button>
<button data-tab="cookies">Cookies (${cookies.length})</button><button data-tab="timings">Timings</button>
<button data-tab="asserts"${on('asserts')}>Asserts (${s.result.asserts.length}${failed ? `, ${failed} failed` : ''})</button><button data-tab="captures">Captures (${captures.length})</button>
<button data-tab="curl">cURL</button></nav>
<section id="body"${on('body')}>${bodyHtml(s)}</section>
<section id="headers"><h4>Response</h4>${table(resHeaders)}<h4>Request</h4>${table(reqHeaders)}</section>
<section id="cookies">${table(cookies)}</section>
<section id="timings">${timingsHtml(s)}</section>
<section id="asserts"${on('asserts')}>${assertsHtml(s)}</section>
<section id="captures">${table(captures)}</section>
<section id="curl"><button id="copyCurl">Copy</button><pre>${esc(s.result.curl_cmd)}</pre></section>
<script nonce="${nonce}">
const vscode = acquireVsCodeApi();
for (const b of document.querySelectorAll('nav button')) b.onclick = () => {
  document.querySelectorAll('nav button,section').forEach(e => e.classList.remove('on'));
  b.classList.add('on'); document.getElementById(b.dataset.tab).classList.add('on');
};
for (const b of document.querySelectorAll('.sub button')) b.onclick = () => {
  const sec = b.closest('section');
  sec.querySelectorAll('.sub button').forEach(e => e.classList.toggle('on', e === b));
  sec.querySelectorAll('.view').forEach(v => v.classList.toggle('hidden', !v.classList.contains(b.dataset.view)));
};
for (const a of document.querySelectorAll('[data-line]')) a.onclick = (e) => { e.preventDefault(); vscode.postMessage({type:'reveal', line:Number(a.dataset.line)}); };
document.getElementById('pin')?.addEventListener('click', () => vscode.postMessage({type:'pin'}));
document.getElementById('unpin')?.addEventListener('click', () => vscode.postMessage({type:'unpin'}));
document.getElementById('copyCurl')?.addEventListener('click', () => vscode.postMessage({type:'copyCurl'}));
document.getElementById('showLog')?.addEventListener('click', () => vscode.postMessage({type:'showLog'}));
</script></body></html>`;
}
