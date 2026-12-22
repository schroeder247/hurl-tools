/**
 * The response viewer's page: a summary bar (method, URL, status, time, size, actions),
 * then Body, Log, Headers, Query, Cookies, Timings, Asserts, Captures and cURL tabs. Pure
 * HTML from a result, no `vscode` import, so it renders in unit tests and mockups.
 */
import type { HurlCall, HurlCertificate, HurlEntryResult } from './run';
import { assertRows } from './assertText';
import { numberText, parseJson } from './json';
import { bodyKind, formatBytes, hexDump, XML_TREE_SCRIPT } from './responseBody';
import { queryRows } from './responseText';
import { runLogOf } from './runLog';
import { LOG_CSS, runLogHtml } from './runLogView';
import { esc, icon, makeNonce, methodClass, pageHead, WebviewAssets } from './webviewKit';

export interface ResponseViewInput {
    file: string;
    /** 1-based request line. */
    line: number;
    result: HurlEntryResult;
    pinned: boolean;
    /** The .hurl file's text, to show each assert as written. */
    source: string;
    /** The tab to open on; without it, the body, or the asserts when one failed. */
    tab?: string;
}

const REASONS: Record<number, string> = {
    100: 'Continue', 101: 'Switching Protocols', 200: 'OK', 201: 'Created', 202: 'Accepted', 204: 'No Content',
    206: 'Partial Content', 301: 'Moved Permanently', 302: 'Found', 303: 'See Other', 304: 'Not Modified',
    307: 'Temporary Redirect', 308: 'Permanent Redirect', 400: 'Bad Request', 401: 'Unauthorized', 403: 'Forbidden',
    404: 'Not Found', 405: 'Method Not Allowed', 406: 'Not Acceptable', 408: 'Request Timeout', 409: 'Conflict',
    410: 'Gone', 413: 'Payload Too Large', 415: 'Unsupported Media Type', 418: "I'm a Teapot", 422: 'Unprocessable Content',
    429: 'Too Many Requests', 500: 'Internal Server Error', 501: 'Not Implemented', 502: 'Bad Gateway',
    503: 'Service Unavailable', 504: 'Gateway Timeout'
};

export function reasonPhrase(status: number): string {
    return REASONS[status] ?? '';
}

function header(headers: { name: string; value: string }[], name: string): string | undefined {
    return headers.find((h) => h.name.toLowerCase() === name.toLowerCase())?.value;
}

/**
 * Context attached to each JSON value, read by the webview/context menu commands. VS Code
 * merges the contexts of every element around the one clicked, so an object or array puts
 * its own on its `<summary>`: on the `<details>`, its `kind` reached the values inside, and
 * Add Assert wrote `exists` or `count ==` for a plain string.
 */
function ctx(jsonPath: string, value: unknown): string {
    // An object or array carries its size, not its JSON: copying every subtree into its
    // node made the page grow with size × depth (a 1 MB body gave 40 MB of HTML).
    // Commands that need the value read it from the body by its path.
    const shape =
        value !== null && typeof value === 'object' && numberText(value) === undefined
            ? Array.isArray(value)
                ? { kind: 'array', count: value.length }
                : { kind: 'object', count: Object.keys(value).length }
            : { value: JSON.stringify(value) };
    return esc(JSON.stringify({ webviewSection: 'jsonValue', jsonPath, ...shape, preventDefaultContextMenuItems: true }));
}

function pathOf(parent: string, key: string | number): string {
    if (typeof key === 'number') {
        return `${parent}[${key}]`;
    }
    return /^[A-Za-z_][A-Za-z0-9_]*$/.test(key) ? `${parent}.${key}` : `${parent}['${key.replace(/\\/g, '\\\\').replace(/'/g, "\\'")}']`;
}

/** Renders JSON as a collapsible tree; every value carries its JSONPath for the context menu. */
export function jsonTree(value: unknown, p: string, key?: string): string {
    const label = key !== undefined ? `<span class="k">${esc(key)}</span><span class="p">: </span>` : '';
    const number = numberText(value) !== undefined;
    if (value !== null && typeof value === 'object' && !number) {
        const isArr = Array.isArray(value);
        const items = isArr
            ? (value as unknown[]).map((v, i) => `<li>${jsonTree(v, pathOf(p, i), String(i))}</li>`)
            : Object.entries(value as Record<string, unknown>).map(([k, v]) => `<li>${jsonTree(v, pathOf(p, k), JSON.stringify(k))}</li>`);
        const n = isArr ? (value as unknown[]).length : Object.keys(value as object).length;
        const summary = isArr ? `[ ${n} ${n === 1 ? 'item' : 'items'} ]` : `{ ${n} ${n === 1 ? 'key' : 'keys'} }`;
        return `<details open><summary title="${esc(p)}" data-vscode-context="${ctx(p, value)}">${label}<span class="t">${summary}</span></summary><ul>${items.join('')}</ul></details>`;
    }
    const cls = value === null ? 'n' : typeof value === 'string' ? 's' : number ? 'num' : 'b';
    return `<span class="leaf" title="${esc(p)}" data-vscode-context="${ctx(p, value)}">${label}<span class="${cls}">${esc(JSON.stringify(value))}</span></span>`;
}

/** Above this size the XML tree is not built (the raw text still shows). */
const XML_TREE_LIMIT = 2 * 1024 * 1024;
/** Above this size the JSON tree is not built either: one node per value gets slow. */
const JSON_TREE_LIMIT = 2 * 1024 * 1024;

const FILTER = '<input class="filter" type="text" placeholder="Filter" aria-label="Filter the tree" spellcheck="false">';

function bodyToolbar(views: string[], active: string, meta: string, filter: boolean): string {
    const seg = views.length > 1
        ? `<div class="seg" role="tablist">${views.map((v) => `<button data-view="${v.toLowerCase()}" class="${v.toLowerCase() === active ? 'on' : ''}">${v}</button>`).join('')}</div>`
        : '';
    return `<div class="toolbar">${seg}<span class="muted grow">${meta}</span>${filter ? FILTER : ''}</div>`;
}

function bodyHtml(v: ResponseViewInput): string {
    const res = v.result.calls.at(-1)?.response;
    if (!res) {
        return empty(v.result.skipped ? 'debug-step-over' : 'circle-slash', v.result.skipped ? 'Not sent.' : 'No response.');
    }
    const type = header(res.headers, 'content-type') ?? '';
    const typeLabel = esc(type.split(';')[0]);
    const kind = bodyKind(type, res.bodyBase64 !== undefined ? undefined : res.bodyText);
    if (res.bodyBase64 !== undefined) {
        const bytes = Buffer.from(res.bodyBase64, 'base64');
        const meta = `${typeLabel ? `${typeLabel} · ` : ''}${formatBytes(bytes.length)}`;
        if (kind === 'image') {
            return `${bodyToolbar([], '', meta, false)}<div class="img-wrap"><img class="img" src="data:${esc(type)};base64,${res.bodyBase64}" alt="Response image"></div>`;
        }
        const shown = bytes.length > 4096 ? ' · first 4 KB shown' : '';
        return `${bodyToolbar([], '', `Binary · ${meta}${shown}`, false)}<pre class="code hex">${esc(hexDump(bytes))}</pre>`;
    }
    const text = res.bodyText ?? '';
    if (text === '') {
        return empty('circle-large-outline', 'Empty body.');
    }
    if (res.bodyTruncated !== undefined) {
        return `${bodyToolbar([], '', `${typeLabel} · ${formatBytes(res.bodyTruncated)} · first ${formatBytes(text.length)} shown`, false)}<pre class="code">${esc(text)}</pre>`;
    }
    const meta = `${typeLabel ? `${typeLabel} · ` : ''}${formatBytes(Buffer.byteLength(text))}`;
    if (kind === 'json') {
        try {
            const value = parseJson(text);
            const raw = esc(JSON.stringify(value, null, 2));
            if (text.length > JSON_TREE_LIMIT) {
                return `${bodyToolbar([], '', `${meta} · too large for the tree`, false)}<pre class="code">${raw}</pre>`;
            }
            const tree = jsonTree(value, '$');
            return `${bodyToolbar(['Tree', 'Raw'], 'tree', meta, true)}
<div class="view tree code">${tree}</div><pre class="view raw code hidden">${raw}</pre>`;
        } catch {
            // Fall through to raw text.
        }
    }
    if ((kind === 'xml' || kind === 'html') && text.length <= XML_TREE_LIMIT) {
        // The webview builds the tree with its DOMParser; each node carries its XPath.
        const views = kind === 'html' ? ['Tree', 'Raw', 'Preview'] : ['Tree', 'Raw'];
        const extra = kind === 'html' ? `<iframe class="view preview hidden" sandbox="" srcdoc="${esc(text)}"></iframe>` : '';
        return `${bodyToolbar(views, 'tree', meta, true)}
<div class="view tree code xml" data-kind="${kind}"></div><pre class="view raw code hidden" id="markup">${esc(text)}</pre>${extra}`;
    }
    if (kind === 'html') {
        return `${bodyToolbar(['Raw', 'Preview'], 'raw', meta, false)}
<pre class="view raw code">${esc(text)}</pre><iframe class="view preview hidden" sandbox="" srcdoc="${esc(text)}"></iframe>`;
    }
    return `${bodyToolbar([], '', meta, false)}<pre class="code">${esc(text)}</pre>`;
}

function empty(codicon: string, text: string): string {
    return `<div class="empty">${icon(codicon)}<div>${esc(text)}</div></div>`;
}

/** A key-value card with a copy button per row. */
function kvCard(title: string, rows: [string, string][], emptyText: string, copyPrefix = ''): string {
    if (rows.length === 0) {
        return `<div class="card"><h3>${esc(title)}</h3><div class="empty small">${esc(emptyText)}</div></div>`;
    }
    const body = rows
        .map(([k, v]) => `<div class="k">${esc(k)}</div><div class="v">${esc(v)}</div><div class="a"><button class="icon-btn" data-copy="${esc(copyPrefix ? `${k}: ${v}` : v)}" title="Copy">${icon('copy')}</button></div>`)
        .join('');
    return `<div class="card"><h3>${esc(title)}<span class="badge">${rows.length}</span></h3><div class="kv">${body}</div></div>`;
}

function cookiesHtml(cookies: Record<string, unknown>[]): string {
    if (cookies.length === 0) {
        return empty('globe', 'No cookies in this response.');
    }
    const flags = (c: Record<string, unknown>) => {
        const out: string[] = [];
        for (const [k, label] of [['domain', 'Domain'], ['path', 'Path'], ['expires', 'Expires'], ['max_age', 'Max-Age'], ['same_site', 'SameSite']] as const) {
            if (c[k] !== undefined && c[k] !== null && c[k] !== '') {
                out.push(`<span class="tag">${label}=${esc(c[k])}</span>`);
            }
        }
        if (c.secure) {
            out.push('<span class="tag">Secure</span>');
        }
        if (c.http_only) {
            out.push('<span class="tag">HttpOnly</span>');
        }
        return out.join('');
    };
    return `<div class="card"><h3>Response cookies<span class="badge">${cookies.length}</span></h3><div class="kv">${cookies
        .map((c) => `<div class="k">${esc(c.name)}</div><div class="v">${esc(c.value)}<div class="tags">${flags(c)}</div></div><div class="a"><button class="icon-btn" data-copy="${esc(c.value)}" title="Copy value">${icon('copy')}</button></div>`)
        .join('')}</div></div>`;
}

function timingsHtml(v: ResponseViewInput): string {
    const t = v.result.calls.at(-1)?.timings;
    if (!t) {
        return empty('watch', 'No timings.');
    }
    // Hurl reports cumulative microseconds from the start of the call.
    const us = (k: string) => Number(t[k] ?? 0);
    const phases: [string, string, number, number][] = [
        ['DNS lookup', 'c1', 0, us('name_lookup')],
        ['TCP connect', 'c2', us('name_lookup'), us('connect')],
        ['TLS handshake', 'c3', us('connect'), us('app_connect') || us('connect')],
        ['Waiting (TTFB)', 'c4', Math.max(us('pre_transfer'), us('app_connect'), us('connect')), us('start_transfer')],
        ['Download', 'c5', us('start_transfer'), us('total')]
    ];
    const total = Math.max(us('total'), 1);
    const ms = (n: number) => `${(n / 1000).toFixed(n < 10000 ? 2 : 1)} ms`;
    const rows = phases
        .filter(([, , a, b]) => b >= a)
        .map(([name, c, a, b]) => `<div class="tl">${name}</div><div class="track"><span class="${c}" style="margin-left:${(a / total) * 100}%;width:${Math.max(((b - a) / total) * 100, 0.4)}%"></span></div><div class="tv">${ms(b - a)}</div>`);
    return `<div class="card"><h3>Waterfall<span class="grow"></span><span class="total">${ms(total)}</span></h3><div class="timings">${rows.join('')}</div></div>`;
}

function assertsHtml(v: ResponseViewInput): string {
    if (v.result.asserts.length === 0) {
        return empty('checklist', 'No asserts on this request. Right-click a value in Body to add one.');
    }
    const rows = assertRows(v.result.asserts, v.source);
    const failed = rows.filter((r) => !r.success);
    const passed = rows.filter((r) => r.success);
    const row = (a: (typeof rows)[number]) =>
        `<div class="assert ${a.success ? 'ok' : 'ko'}">${icon(a.success ? 'pass-filled' : 'error')}<div class="grow"><code>${esc(a.text)}</code>${a.message ? `<pre>${esc(a.message)}</pre>` : ''}</div><a data-line="${a.line}" title="Go to the assert">line ${a.line}</a></div>`;
    return `<div class="card"><h3>${failed.length ? `<span class="pill ko">${failed.length} failed</span>` : ''}<span class="pill ok">${passed.length} passed</span></h3>${[...failed, ...passed].map(row).join('')}</div>`;
}

function statusPill(v: ResponseViewInput): string {
    const res = v.result.calls.at(-1)?.response;
    if (!res) {
        return v.result.skipped ? `<span class="pill skip">${icon('debug-step-over')} Skipped</span>` : `<span class="pill ko">${icon('error')} No response</span>`;
    }
    const cls = res.status < 300 ? 'ok' : res.status < 400 ? 'info' : 'ko';
    return `<span class="pill ${cls}" title="${esc(res.http_version)}">${res.status} ${esc(reasonPhrase(res.status))}</span>`;
}

/** The URL with its origin dimmed: the path is what tells requests apart. */
function urlHtml(url: string): string {
    try {
        const u = new URL(url);
        return `<span class="origin">${esc(u.origin)}</span>${esc(`${u.pathname}${u.search}`)}`;
    } catch {
        return esc(url);
    }
}


/** Hurl's certificate dates (`2026-01-10 08:29:52 UTC`) as a Date, or undefined. */
export function certDate(s: string | undefined): Date | undefined {
    if (!s) {
        return undefined;
    }
    const d = new Date(s.trim().replace(/ UTC$/, 'Z').replace(' ', 'T'));
    return Number.isNaN(d.getTime()) ? undefined : d;
}

/** How a certificate's validity reads on `now`: days left, or why it's not valid. */
export function certValidity(c: HurlCertificate, now: Date = new Date()): { level: 'ok' | 'warn' | 'ko'; text: string } | undefined {
    const from = certDate(c.start_date);
    const to = certDate(c.expire_date);
    if (!to) {
        return undefined;
    }
    const day = 24 * 3600 * 1000;
    if (from && now < from) {
        return { level: 'ko', text: `Not valid until ${c.start_date}` };
    }
    const left = Math.floor((to.getTime() - now.getTime()) / day);
    if (now > to) {
        const ago = Math.max(1, Math.floor((now.getTime() - to.getTime()) / day));
        return { level: 'ko', text: `Expired ${ago} ${ago === 1 ? 'day' : 'days'} ago` };
    }
    if (left < 1) {
        return { level: 'warn', text: 'Expires today' };
    }
    return { level: left < 30 ? 'warn' : 'ok', text: `Expires in ${left} ${left === 1 ? 'day' : 'days'}` };
}

/** `CN=example.com,O=Acme` → the CN, else the whole name. */
function commonName(dn: string | undefined): string | undefined {
    const m = dn?.match(/(?:^|[,/]\s*)CN\s*=\s*([^,/]+)/);
    return m ? m[1].trim() : dn;
}

function certificateHtml(c: HurlCertificate | undefined, now?: Date): string {
    if (!c) {
        return empty('lock', 'No TLS certificate: the request was not sent over HTTPS.');
    }
    const validity = certValidity(c, now);
    const rows: [string, string][] = [];
    const add = (k: string, v: string | undefined) => {
        if (v) {
            rows.push([k, v]);
        }
    };
    add('Subject', c.subject);
    add('Issuer', c.issuer);
    add('Valid from', c.start_date);
    add('Expires', c.expire_date);
    add('Serial number', c.serial_number);
    const names = (c.subject_alt_name ?? '').split(/,\s*/).map((n) => n.trim()).filter(Boolean);
    const head = `<div class="cert-head">${icon(validity?.level === 'ok' ? 'lock' : 'unlock')}<div class="grow"><div class="cert-cn">${esc(commonName(c.subject) ?? 'Certificate')}</div><div class="muted">Issued by ${esc(commonName(c.issuer) ?? 'unknown')}${c.subject && c.subject === c.issuer ? ' <span class="tag">Self-signed</span>' : ''}</div></div>${validity ? `<span class="pill ${validity.level}">${esc(validity.text)}</span>` : ''}</div>`;
    const san = names.length
        ? `<div class="card"><h3>Subject alternative names<span class="badge">${names.length}</span></h3><div class="tags pad">${names.map((n) => `<span class="tag">${esc(n)}</span>`).join('')}</div></div>`
        : '';
    const pem = c.value
        ? `<div class="card curl"><h3>PEM</h3><button class="icon-btn" data-copy="${esc(c.value)}" title="Copy the certificate">${icon('copy')}</button><pre class="code" style="border:none">${esc(c.value)}</pre></div>`
        : '';
    return `<div class="card">${head}</div>${kvCard('Certificate', rows, '')}${san}${pem}
<p class="muted small-note">Assert on it with <code>certificate "Expire-Date" daysAfterNow &gt; 30</code>.</p>`;
}

/** A hop's URL: only its path when it stays on the previous hop's origin. */
function hopUrlHtml(url: string, previous: string | undefined): string {
    try {
        const u = new URL(url);
        if (previous && new URL(previous).origin === u.origin) {
            return esc(`${u.pathname}${u.search}`);
        }
    } catch {
        // Not a URL: show it as is.
    }
    return urlHtml(url);
}

/** Every call before the last, as the steps Hurl followed (with \`location: true\`). */
function redirectsHtml(calls: HurlCall[]): string {
    const hops = calls.map((c, i) => {
        const last = i === calls.length - 1;
        const res = c.response;
        const cls = res.status < 300 ? 'ok' : res.status < 400 ? 'info' : 'ko';
        const location = header(res.headers, 'location');
        const headers = res.headers.map((h) => `<div class="k">${esc(h.name)}</div><div class="v">${esc(h.value)}</div><div class="a"></div>`).join('');
        return `<li class="hop${last ? ' last' : ''}"><details><summary><span class="step">${i + 1}</span><span class="chip ${methodClass(c.request.method)}">${esc(c.request.method)}</span><span class="url grow" title="${esc(c.request.url)}">${hopUrlHtml(c.request.url, calls[i - 1]?.request.url)}</span><span class="pill ${cls}">${res.status} ${esc(reasonPhrase(res.status))}</span></summary>
<div class="kv">${headers}</div></details>${location && !last ? `<div class="to muted">${icon('arrow-down')} Location: ${esc(location)}</div>` : ''}</li>`;
    });
    return `<div class="card"><h3>Redirect chain<span class="badge">${calls.length - 1}</span></h3><ol class="hops">${hops.join('')}</ol></div>`;
}

export const RESPONSE_CSS = `
.summary{position:sticky;top:0;z-index:2;background:var(--vscode-editor-background);padding:12px 0 0}
.line1{display:flex;align-items:center;gap:10px;min-width:0}
.url{font-family:var(--mono);font-size:var(--vscode-editor-font-size);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.origin{color:var(--muted)}
.line2{display:flex;align-items:center;gap:14px;margin-top:8px;color:var(--muted);font-size:12px;flex-wrap:wrap}
.line2 .stat{display:inline-flex;align-items:center;gap:4px}
.line2 .actions{margin-left:auto;display:flex;gap:2px}
.toolbar{flex-wrap:wrap}.toolbar .muted{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.tabs{margin-top:10px;flex-wrap:wrap;row-gap:0}
section{display:none}section.on{display:block}
.code{font-family:var(--mono);font-size:var(--vscode-editor-font-size)}
pre.code{white-space:pre-wrap;word-break:break-all;margin:0;padding:10px 12px;border:1px solid var(--border);border-radius:6px;background:var(--vscode-textCodeBlock-background,transparent)}
pre.hex{white-space:pre;word-break:normal;overflow-x:auto}
.toolbar .filter{max-width:200px;min-width:100px;flex:1}
.tree{padding:8px 4px;line-height:1.6}
.tree ul{list-style:none;margin:0;padding-left:18px;border-left:1px solid var(--vscode-tree-indentGuidesStroke,var(--border));margin-left:5px}
.tree details>summary{cursor:pointer;list-style:none;border-radius:3px;padding:0 4px}
.tree details>summary::-webkit-details-marker{display:none}
.tree details>summary::before{content:'\\eab6';font-family:codicon;font-size:14px;display:inline-block;width:16px;vertical-align:text-bottom;color:var(--muted);transition:transform .1s}
.tree details[open]>summary::before{transform:rotate(90deg)}
.tree .leaf{display:inline-block;padding:0 4px 0 20px;border-radius:3px}
.k{color:var(--vscode-symbolIcon-propertyForeground,var(--vscode-debugTokenExpression-name,var(--vscode-foreground)))}.p{color:var(--muted)}
.s{color:var(--vscode-debugTokenExpression-string)}.num{color:var(--vscode-debugTokenExpression-number)}
.b,.n{color:var(--vscode-debugTokenExpression-boolean)}.t{color:var(--muted);font-size:.9em}
.leaf:hover,.tree summary:hover{background:var(--vscode-list-hoverBackground)}
.xml .tag{color:var(--vscode-symbolIcon-classForeground,var(--vscode-foreground))}.xml .attr{color:var(--vscode-symbolIcon-propertyForeground,var(--vscode-foreground))}
.xml .attr:hover{background:var(--vscode-list-hoverBackground)}
.tree .match{background:var(--vscode-editor-findMatchHighlightBackground)}
iframe{width:100%;height:70vh;border:1px solid var(--border);border-radius:6px;background:white}
.img-wrap{padding:12px;border:1px solid var(--border);border-radius:6px;background:repeating-conic-gradient(color-mix(in srgb,var(--muted) 15%,transparent) 0 25%,transparent 0 50%) 0 0/16px 16px;text-align:center}
.img{max-width:100%}
.empty.small{padding:12px;align-items:flex-start}
.tags{display:flex;flex-wrap:wrap;gap:4px;margin-top:4px}
.tag{font-family:var(--vscode-font-family);font-size:11px;padding:0 6px;border-radius:3px;background:var(--vscode-badge-background);color:var(--vscode-badge-foreground)}
.timings{display:grid;grid-template-columns:max-content 1fr max-content;gap:8px 14px;padding:12px;align-items:center}
.tl{color:var(--muted)}.tv{font-family:var(--mono);text-align:right}
.track{height:8px;background:color-mix(in srgb,var(--muted) 12%,transparent);border-radius:4px;overflow:hidden}
.track span{display:block;height:100%;border-radius:4px}
.c1{background:var(--vscode-charts-purple)}.c2{background:var(--vscode-charts-orange)}.c3{background:var(--vscode-charts-yellow)}.c4{background:var(--vscode-charts-green)}.c5{background:var(--vscode-charts-blue)}
.total{font-family:var(--mono);text-transform:none;letter-spacing:0;color:var(--vscode-foreground)}
.assert{display:flex;gap:10px;align-items:flex-start;padding:8px 12px;border-bottom:1px solid color-mix(in srgb,var(--border) 60%,transparent)}
.assert:last-child{border-bottom:none}
.assert.ok>.codicon{color:var(--ok)}.assert.ko>.codicon{color:var(--ko)}
.assert pre{margin:6px 0 0;padding:6px 8px;border-radius:4px;background:color-mix(in srgb,var(--ko) 10%,transparent);font-family:var(--mono);white-space:pre-wrap}
.assert a{white-space:nowrap;font-size:12px}
.curl{position:relative}.curl .icon-btn{position:absolute;top:6px;right:6px}
.hops{list-style:none;margin:0;padding:8px 12px}
.hop details>summary{display:flex;align-items:center;gap:8px;cursor:pointer;padding:4px 0;list-style:none;min-width:0}
.hop details>summary::-webkit-details-marker{display:none}
.hop .kv{margin:4px 0 8px 28px}
.hop .url{white-space:normal;overflow-wrap:anywhere;overflow:visible}.hop .pill{flex-shrink:0}
.hop .to{margin:0 0 4px 28px;font-size:12px;display:flex;align-items:center;gap:4px;word-break:break-all}
.step{display:inline-flex;align-items:center;justify-content:center;min-width:20px;height:20px;border-radius:10px;background:var(--vscode-badge-background);color:var(--vscode-badge-foreground);font-size:11px}
.hop.last .step{background:var(--vscode-button-background);color:var(--vscode-button-foreground)}
.cert-head{display:flex;align-items:center;gap:12px;padding:12px}
.cert-head>.codicon{font-size:22px}
.cert-cn{font-family:var(--mono);font-size:1.1em}
.tags.pad{padding:12px}
.small-note{font-size:12px;margin:8px 2px}
${LOG_CSS}`;

/** The response page for one entry's result. */
export function renderResponseHtml(a: WebviewAssets, v: ResponseViewInput): string {
    const call = v.result.calls.at(-1);
    const res = call?.response;
    const nonce = makeNonce();
    const failed = v.result.asserts.filter((x) => !x.success).length;
    const assertCount = assertRows(v.result.asserts, v.source).length;
    const cookies = res?.cookies ?? [];
    const captures = v.result.captures.map((c) => [c.name, typeof c.value === 'string' ? c.value : JSON.stringify(c.value, null, 2)] as [string, string]);
    const query = queryRows(call?.request);
    const reqHeaders = (call?.request.headers ?? []).map((h) => [h.name, h.value] as [string, string]);
    const resHeaders = (res?.headers ?? []).map((h) => [h.name, h.value] as [string, string]);
    // On a failure, open on what went wrong instead of the body.
    const firstFailure = v.result.asserts.find((x) => !x.success);
    const startTab = v.tab ?? (firstFailure ? 'asserts' : 'body');
    const tab = (id: string, label: string, count?: number, ko?: number) =>
        `<button role="tab" data-tab="${id}"${id === startTab ? ' class="on"' : ''}>${label}${ko ? `<span class="badge ko">${ko}</span>` : count !== undefined ? `<span class="badge">${count}</span>` : ''}</button>`;
    const size = res?.bodyBase64 !== undefined
        ? Buffer.from(res.bodyBase64, 'base64').length
        : res?.bodyTruncated ?? (res?.bodyText !== undefined ? Buffer.byteLength(res.bodyText) : undefined);
    const hasBody = !!res && (res.bodyBase64 !== undefined || (res.bodyText ?? '') !== '');
    const isText = hasBody && res?.bodyBase64 === undefined;
    const name = v.file.split(/[\\/]/).pop() ?? v.file;
    const redirects = v.result.calls.length - 1;
    const certificate = res?.certificate;
    const run = runLogOf(v.result);
    const retries = v.result.retries ? `<span class="stat">${icon('refresh')} ${v.result.retries} ${v.result.retries === 1 ? 'retry' : 'retries'}</span>` : '';

    let banner = '';
    if (firstFailure) {
        banner = `<div class="banner ko">${icon('error')}<div class="grow"><a data-line="${firstFailure.line}">Line ${firstFailure.line}</a> failed${failed > 1 ? ` (and ${failed - 1} more)` : ''}<pre>${esc(firstFailure.message ?? 'assert failed')}</pre></div></div>`;
    } else if (!res && v.result.skipped) {
        banner = `<div class="banner skip">${icon('debug-step-over')}<div>Skipped: ${esc(v.result.skipped)}. The request was not sent.</div></div>`;
    } else if (!res) {
        banner = `<div class="banner ko">${icon('error')}<div>No response. <a id="showLog">Show the log</a> for Hurl's error.</div></div>`;
    }

    return `<!DOCTYPE html>
<html lang="en"><head>${pageHead(a, nonce, RESPONSE_CSS, `Response ${name}:${v.line}`, '; frame-src \'self\' data:')}</head><body>
<div class="summary">
<div class="line1"><span class="chip ${methodClass(call?.request.method)}">${esc(call?.request.method ?? '—')}</span>
<span class="url grow" title="${esc(call?.request.url ?? '')}">${urlHtml(call?.request.url ?? '')}</span>${statusPill(v)}</div>
<div class="line2">
<span class="stat" title="Total time">${icon('watch')} ${v.result.time} ms</span>
${size !== undefined ? `<span class="stat" title="Body size">${icon('file-binary')} ${formatBytes(size)}</span>` : ''}
${res ? `<span class="stat" title="HTTP version">${esc(res.http_version)}</span>` : ''}${retries}
${redirects > 0 ? `<a class="stat" data-goto="redirects" title="Show the redirect chain">${icon('arrow-swap')} ${redirects} ${redirects === 1 ? 'redirect' : 'redirects'}</a>` : ''}
${certificate ? `<a class="stat" data-goto="tls" title="Show the TLS certificate">${icon('lock')} TLS</a>` : ''}
<a class="stat" data-line="${v.line}" title="Go to the request">${icon('go-to-file')} ${esc(name)}:${v.line}</a>
<span class="actions">
${isText ? `<button class="icon-btn" id="openInEditor" title="Open the body in a read-only editor (search, fold, Save As…)">${icon('go-to-file')}</button>` : ''}
${hasBody ? `<button class="icon-btn" id="saveBody" title="Save the body to a file">${icon('save')}</button>` : ''}
<button class="icon-btn" id="copyCurl" title="Copy as cURL">${icon('terminal')}</button>
${v.pinned ? `<button class="icon-btn on" id="unpin" title="Pinned: let the next response replace this one">${icon('pinned')}</button>` : `<button class="icon-btn" id="pin" title="Pin: keep this response open in its own tab">${icon('pin')}</button>`}
</span></div>
${banner}
<nav class="tabs" role="tablist">
${tab('body', 'Body')}${tab('log', 'Log', run && run.log.nodes.length + run.log.dropped)}${tab('headers', 'Headers', resHeaders.length)}${query.length ? tab('query', 'Query', query.length) : ''}${tab('cookies', 'Cookies', cookies.length)}
${tab('timings', 'Timings')}${redirects > 0 ? tab('redirects', 'Redirects', redirects) : ''}${certificate ? tab('tls', 'TLS') : ''}${tab('asserts', 'Asserts', assertCount, failed)}${tab('captures', 'Captures', captures.length)}${tab('curl', 'cURL')}
</nav></div>
<section id="body"${startTab === 'body' ? ' class="on"' : ''}>${bodyHtml(v)}</section>
<section id="log"${startTab === 'log' ? ' class="on"' : ''}>${run ? runLogHtml(run.log, run.id) : empty('list-tree', 'This result has no log: it is from an older run. Send the request again to see every step and where each value came from.')}</section>
<section id="headers">${kvCard('Response headers', resHeaders, 'No response headers.', 'h')}${kvCard('Request headers', reqHeaders, 'No request headers.', 'h')}</section>
${query.length ? `<section id="query">${kvCard('Query parameters', query, '')}</section>` : ''}
<section id="cookies">${cookiesHtml(cookies)}</section>
<section id="timings">${timingsHtml(v)}</section>
${redirects > 0 ? `<section id="redirects">${redirectsHtml(v.result.calls)}</section>` : ''}
${certificate ? `<section id="tls">${certificateHtml(certificate)}</section>` : ''}
<section id="asserts"${startTab === 'asserts' ? ' class="on"' : ''}>${assertsHtml(v)}</section>
<section id="captures">${captures.length ? kvCard('Captured variables', captures, '') : empty('symbol-variable', 'Nothing captured. Right-click a value in Body to capture it.')}</section>
<section id="curl"><div class="curl card"><button class="icon-btn" id="copyCurl2" title="Copy">${icon('copy')}</button><pre class="code" style="border:none">${esc(v.result.curl_cmd)}</pre></div></section>
<script nonce="${nonce}">
const vscode = acquireVsCodeApi();
const post = (type, extra) => vscode.postMessage({ type, ...extra });
for (const b of document.querySelectorAll('.tabs button')) b.addEventListener('click', () => {
  document.querySelectorAll('.tabs button,section').forEach(e => e.classList.remove('on'));
  b.classList.add('on'); document.getElementById(b.dataset.tab).classList.add('on');
  window.scrollTo(0, 0);
  if (b.dataset.tab === 'log') document.querySelector('.ls.here')?.scrollIntoView({ block: 'center' });
});
window.addEventListener('message', (e) => { if (e.data?.type === 'tab') document.querySelector('.tabs button[data-tab="' + e.data.tab + '"]')?.click(); });
if (document.querySelector('#log.on')) document.querySelector('.ls.here')?.scrollIntoView({ block: 'center' });
for (const a of document.querySelectorAll('[data-goto]')) a.addEventListener('click', (e) => { e.preventDefault(); document.querySelector('.tabs button[data-tab="' + a.dataset.goto + '"]')?.click(); });
for (const b of document.querySelectorAll('.seg button')) b.addEventListener('click', () => {
  const sec = b.closest('section');
  sec.querySelectorAll('.seg button').forEach(e => e.classList.toggle('on', e === b));
  sec.querySelectorAll('.view').forEach(v => v.classList.toggle('hidden', !v.classList.contains(b.dataset.view)));
  sec.querySelector('.filter')?.classList.toggle('hidden', b.dataset.view !== 'tree');
});
for (const a of document.querySelectorAll('[data-line]')) a.addEventListener('click', (e) => { e.preventDefault(); post('reveal', { line: Number(a.dataset.line) }); });
for (const b of document.querySelectorAll('[data-copy]')) b.addEventListener('click', () => post('copy', { text: b.dataset.copy }));
for (const a of document.querySelectorAll('[data-by],[data-diff],[data-open]')) a.addEventListener('click', (e) => {
  e.preventDefault(); e.stopPropagation();
  const d = a.dataset;
  if (d.by) post('openBy', { step: Number(d.step), by: JSON.parse(d.by) });
  else if (d.diff) post('diffStep', { step: Number(d.diff) });
  else post('openStep', { step: Number(d.open) });
});
const on = (id, type) => document.getElementById(id)?.addEventListener('click', () => post(type));
on('pin', 'pin'); on('unpin', 'unpin'); on('copyCurl', 'copyCurl'); on('copyCurl2', 'copyCurl'); on('showLog', 'showLog');
on('logText', 'logText');
on('saveBody', 'saveBody'); on('openInEditor', 'openInEditor');
${XML_TREE_SCRIPT}
// Filter: keep the rows whose text matches, with their parents, and open them.
const filter = document.querySelector('.filter');
filter?.addEventListener('input', () => {
  const q = filter.value.trim().toLowerCase();
  for (const li of document.querySelectorAll('.tree li')) {
    const hit = !q || li.textContent.toLowerCase().includes(q);
    li.classList.toggle('hidden', !hit);
    if (q && hit) li.querySelectorAll(':scope > details').forEach(d => d.open = true);
  }
});
</script></body></html>`;
}
