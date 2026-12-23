/**
 * The Log tab of the response viewer: every step of the run, with what was written and
 * what was put in, and by what. Pure HTML from a run log, like responseView.ts.
 */
import { formatBytes } from './responseBody';
import { bodyPart, By, byText, changes, hurlHeaders, lineDiff, LogNode, requestLine, requestRows, resultRows, Row, RunLog, stepNotes } from './runLog';
import { esc, icon, methodClass } from './webviewKit';

/** Steps the page shows: the text document has them all. */
const MAX_NODES = 500;
/** Characters of details the page carries before steps show only their first line. */
const MAX_DETAILS = 3 * 1024 * 1024;
const MAX_BODY = 8 * 1024;

export const LOG_CSS = `
.log{margin:4px 0 0}
.ls{border-bottom:1px solid color-mix(in srgb,var(--border) 60%,transparent)}
.ls>summary{display:flex;align-items:center;gap:8px;padding:6px 4px;cursor:pointer;list-style:none;min-width:0;border-radius:3px}
.ls>summary::-webkit-details-marker{display:none}
.ls>summary::before{content:'\\eab6';font-family:codicon;font-size:14px;color:var(--muted);transition:transform .1s}
.ls[open]>summary::before{transform:rotate(90deg)}
.ls>summary:hover{background:var(--vscode-list-hoverBackground)}
.ls.here>summary{background:var(--vscode-list-inactiveSelectionBackground,var(--vscode-list-hoverBackground))}
.ls .no{color:var(--muted);min-width:18px;text-align:right;font-family:var(--mono);font-size:12px}
.ls .url{flex:1 1 auto;min-width:80px}
.ls .note{color:var(--muted);font-size:12px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;flex:0 1 auto}
.ls .count{font-family:var(--mono);font-size:12px;white-space:nowrap}
.plus{color:var(--vscode-gitDecoration-addedResourceForeground,var(--ok))}.minus{color:var(--vscode-gitDecoration-deletedResourceForeground,var(--ko))}.tilde{color:var(--vscode-gitDecoration-modifiedResourceForeground,var(--warn))}
.ld{padding:2px 4px 10px 26px}
.ld h4{margin:8px 0 2px;font-size:11px;font-weight:600;text-transform:uppercase;letter-spacing:.06em;color:var(--muted);display:flex;align-items:center;gap:8px}
.lr{display:grid;grid-template-columns:14px minmax(0,1fr) minmax(0,max-content);gap:0 8px;padding:1px 6px;font-family:var(--mono);font-size:var(--vscode-editor-font-size);border-radius:2px}
.lr .txt{overflow-wrap:anywhere;white-space:pre-wrap}
.ld>.lr .txt{max-height:14em;overflow:auto}
.lr .by{font-family:var(--vscode-font-family);font-size:12px;color:var(--muted);text-align:right;max-width:40vw;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.lr.add{background:var(--vscode-diffEditor-insertedLineBackground,color-mix(in srgb,var(--ok) 12%,transparent))}
.lr.del{background:var(--vscode-diffEditor-removedLineBackground,color-mix(in srgb,var(--ko) 12%,transparent))}
.lr.mod{background:color-mix(in srgb,var(--warn) 12%,transparent)}
.lr .old{text-decoration:line-through;opacity:.7}
.bd{margin:2px 0 0 22px;max-height:320px;overflow:auto;border:1px solid var(--border);border-radius:4px}
.bd .lr{grid-template-columns:14px minmax(0,1fr)}
.ld .quiet{color:var(--muted);font-size:12px;padding:2px 6px}
.legend{display:inline-flex;gap:12px;flex-wrap:wrap}
`;

/** A link to what set a value; plain text when there is nothing to open. */
function byLink(by: By, step: number): string {
    const text = esc(byText(by));
    const opens = by.script || by.kind === 'auth' || by.kind === 'settings' || (by.kind === 'file' && by.line) || (by.kind === 'response' && by.from) || (by.kind === 'variable' && by.from?.startsWith('.hurl/'));
    return opens ? `<a data-by="${esc(JSON.stringify(by))}" data-step="${step}" title="Open ${text}">${text}</a>` : `<span title="${text}">${text}</span>`;
}

const CLASS = { '+': 'add', '-': 'del', '~': 'mod', ' ': '' } as const;
const SIGN = { '+': 'plus', '-': 'minus', '~': 'tilde', ' ': '' } as const;

const cut = (s: string): string => (s.length > MAX_BODY ? `${s.slice(0, MAX_BODY)}…` : s);

function rowHtml(r: Row, step: number): string {
    const label = r.what === 'Header' ? '' : `<span class="muted">${esc(r.what)} </span>`;
    const name = r.name ? `<span class="k">${esc(r.name)}</span>` : '';
    const sep = r.name && (r.value !== undefined || r.before !== undefined) ? '<span class="p">: </span>' : '';
    const value = r.op === '-' ? esc(cut(r.before ?? ''))
        : r.op === '~' && r.before !== undefined ? `<span class="old">${esc(cut(r.before))}</span> <span class="p">→</span> ${esc(cut(r.value ?? ''))}`
            : esc(cut(r.value ?? ''));
    return `<div class="lr ${CLASS[r.op]}"><span class="${SIGN[r.op]}">${r.op === '-' ? '−' : r.op}</span><span class="txt">${label}${name}${sep}${value}</span><span class="by">${byLink(r.by, step)}</span></div>`;
}

function bodyHtml(node: LogNode): string {
    const p = bodyPart(node.step);
    if (!p) {
        return '';
    }
    const op = p.op === 'written' ? ' ' : p.op === 'changed' ? '~' : '+';
    const size = p.value === undefined ? `${formatBytes(p.size ?? 0)}, not text` : p.size ? `${formatBytes(p.size)}, first ${formatBytes(p.value.length)} kept` : '';
    const head = rowHtml({ op, what: 'Body', name: '', value: size, by: p.by }, node.step.id);
    if (p.value === undefined) {
        return head;
    }
    const lines = p.before !== undefined ? lineDiff(p.before, p.value) : undefined;
    const rows = lines
        ? lines.map((l) => `<div class="lr ${CLASS[l.op]}"><span class="${SIGN[l.op]}">${l.op === '-' ? '−' : l.op}</span><span class="txt">${esc(cut(l.text))}</span></div>`).join('')
        : `<div class="lr"><span></span><span class="txt">${esc(cut(p.value))}</span></div>`;
    return `${head}<div class="bd">${rows}</div>`;
}

function detailsHtml(node: LogNode): string {
    const { step, entry } = node;
    const out: string[] = [];
    if (step.sent.length) {
        const { added, changed, removed } = changes(step);
        const diff = added + changed + removed ? `<a data-diff="${step.id}" title="Compare the request as written with what was sent">Compare written and sent</a>` : '';
        const rows = requestRows(step).map((r) => rowHtml(r, step.id)).join('');
        const quiet = hurlHeaders(step);
        out.push(`<h4>Request <span class="grow"></span>${diff}</h4>`, rows, bodyHtml(node));
        if (quiet.length) {
            out.push(`<div class="quiet" title="${esc(quiet.map((p) => `${p.name}: ${p.value ?? ''}`).join('\n'))}">Hurl added ${esc(quiet.map((p) => p.name).join(', '))}</div>`);
        }
    }
    if (step.variables?.length) {
        out.push('<h4>Variables it used</h4>', ...step.variables.map((v) => rowHtml({ op: ' ', what: '', name: `{{${v.name}}}`, value: v.value === undefined ? undefined : typeof v.value === 'string' ? v.value : JSON.stringify(v.value), by: v.by }, step.id)));
    }
    const results = resultRows(node);
    if (results.length) {
        out.push('<h4>What it set</h4>', ...results.map((r) => rowHtml(r, step.id)));
    }
    const failed = entry?.asserts.filter((a) => !a.success) ?? [];
    if (failed.length) {
        out.push('<h4>Failed</h4>', ...failed.map((a) => `<div class="lr del"><span class="minus">!</span><span class="txt">${esc(a.message ?? 'failed')}</span><span class="by">${byLink({ kind: 'file', line: a.line }, step.id)}</span></div>`));
    }
    return out.join('');
}

function stepHtml(node: LogNode, here: boolean, details: string): string {
    const { step, entry, depth, number } = node;
    const { method, url } = requestLine(step, entry);
    const status = entry?.calls.at(-1)?.response.status;
    const failed = entry?.asserts.some((a) => !a.success);
    const pill = status !== undefined
        ? `<span class="pill ${failed ? 'ko' : status < 300 ? 'ok' : status < 400 ? 'info' : 'warn'}">${status}</span>`
        : step.endedBy || entry?.skipped ? '<span class="pill skip">Skipped</span>' : '<span class="pill ko">No response</span>';
    const c = changes(step);
    const count = [c.added && `<span class="plus">+${c.added}</span>`, c.changed && `<span class="tilde">~${c.changed}</span>`, c.removed && `<span class="minus">−${c.removed}</span>`].filter(Boolean).join(' ');
    const title = [c.added && `${c.added} added`, c.changed && `${c.changed} changed`, c.removed && `${c.removed} removed`].filter(Boolean).join(', ');
    const notes = stepNotes(step).map((n) => `${esc(n.text)}${n.by ? ` ${byLink(n.by, step.id)}` : ''}`).join(', ');
    const name = step.name ? `<span class="nm">${esc(step.name)}</span>` : '';
    let path = url;
    try {
        const u = new URL(url);
        path = `${u.pathname}${u.search}`;
    } catch {
        // Not a URL: show it as it is.
    }
    return `<details class="ls${here ? ' here' : ''}" data-id="${step.id}"${here ? ' open' : ''} style="margin-left:${Math.min(depth, 8) * 22}px"><summary>
<span class="no">${number ?? '↳'}</span>${method ? `<span class="chip ${methodClass(method)}">${esc(method)}</span>` : ''}${name}<span class="url" title="${esc(url)}">${esc(path || (name ? '' : `${step.file.split(/[\\/]/).pop()}:${step.line}`))}</span>
${notes ? `<span class="note">${notes}</span>` : ''}${count ? `<span class="count" title="${title}">${count}</span>` : ''}${pill}
${entry?.calls.length ? `<button class="icon-btn" data-open="${step.id}" title="Open this response">${icon('globe')}</button>` : ''}</summary>
<div class="ld">${details}</div></details>`;
}

/** The Log tab: `current` is the step whose response the viewer shows. */
export function runLogHtml(log: RunLog, current: number): string {
    const at = Math.max(log.nodes.findIndex((n) => n.step.id === current), 0);
    // A long loop: the steps around this one.
    const from = Math.max(0, Math.min(at - MAX_NODES / 2, log.nodes.length - MAX_NODES));
    const nodes = log.nodes.slice(from, from + MAX_NODES);
    let used = 0;
    const html = nodes.map((n) => {
        const here = n.step.id === current;
        let details = here || used < MAX_DETAILS ? detailsHtml(n) : '';
        used += details.length;
        details ||= '<div class="quiet">Too much to show here: open the log as text.</div>';
        return stepHtml(n, here, details);
    });
    const total = log.nodes.length + log.dropped;
    const left = total - nodes.length;
    return `<div class="toolbar"><span class="muted grow">${total} ${total === 1 ? 'request' : 'requests'} sent or skipped${left ? `, ${from ? `${from + 1} to ${from + nodes.length}` : `the first ${nodes.length}`} shown` : ''} <span class="legend"><span><span class="plus">+</span> put in</span><span><span class="tilde">~</span> changed</span><span><span class="minus">−</span> taken out</span></span></span>
<button class="btn" id="logText" title="Every step in a read-only editor, to search or save">${icon('go-to-file')} Open as Text</button></div>
<div class="log">${html.join('')}</div>`;
}
