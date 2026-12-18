/**
 * The request form's page: headers, query parameters and a form or multipart body as
 * editable rows, with fields, types and choices from the project's schemas. The page
 * renders from a `FormState` that the extension posts on every change of the .hurl
 * text, and posts back one `FormOp` per edit. Pure HTML, no `vscode` import.
 */
import type { FormKind, RequestForm } from './formModel';
import { esc, icon, makeNonce, pageHead, WebviewAssets } from './webviewKit';

/** A JSON schema's view of a body's fields, as `hurl/requestSchema` returns it. */
export interface FieldSchema {
    name: string;
    path: string;
    required: string[];
    additionalProperties?: unknown;
    properties: Record<string, Record<string, unknown>>;
}

export interface QuerySchema {
    operation: string;
    params: { name: string; required: boolean; schema?: Record<string, unknown>; description?: string }[];
}

export interface RequestSchemas {
    form?: FieldSchema | null;
    multipart?: FieldSchema | null;
    /** A JSON body schema, with the snippet that fills it (tab stops for each field). */
    json?: { name: string; path: string; snippet: string } | null;
    query?: QuerySchema | null;
}

export interface FormState {
    /** The .hurl file's name, shown as a link to the request. */
    fileName: string;
    form?: RequestForm;
    schemas?: RequestSchemas;
    /** Variables the project defines, offered in value fields. */
    variables?: string[];
}

export const FORM_CSS = `
.summary{position:sticky;top:0;z-index:2;background:var(--vscode-editor-background);padding:12px 0 10px;border-bottom:1px solid var(--border)}
.line1{display:flex;align-items:center;gap:10px;min-width:0}
.url{font-family:var(--mono);font-size:var(--vscode-editor-font-size);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.sub{display:flex;gap:12px;margin-top:6px;color:var(--muted);font-size:12px;align-items:center}
.sync{display:inline-flex;align-items:center;gap:4px}
.card>h3{flex-wrap:wrap}.card>h3 .grow{flex:1}
.card>h3 .seg{text-transform:none;letter-spacing:0}
.rows{display:grid;grid-template-columns:minmax(70px,1fr) minmax(90px,2fr) auto;gap:6px 8px;padding:10px 12px;align-items:start}
.rows.mp{grid-template-columns:minmax(70px,1fr) minmax(64px,78px) minmax(90px,2fr) auto}
.rows>*{min-width:0}
.rows .hd{font-size:11px;color:var(--muted);text-transform:uppercase;letter-spacing:.05em;padding:0 2px}
.cell{display:flex;flex-direction:column;gap:2px;min-width:0}
.cell .hint{font-size:11px;color:var(--muted);padding:0 2px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.cell .hint.warn{color:var(--warn)}
.name-wrap{display:flex;align-items:center;gap:4px}
.req{color:var(--ko);font-weight:700}.name-wrap .req,.name-wrap .noreq{width:8px;flex:none}
.rows:empty{display:none}
.file{display:flex;flex-wrap:wrap;gap:4px;align-items:center}.file>input:first-child{flex:2 1 90px}
.file input.ct{flex:1 1 80px;max-width:140px;font-family:var(--vscode-font-family)}
.adder{display:flex;flex-wrap:wrap;gap:6px;align-items:center;padding:0 12px 12px}
.suggest{font:inherit;font-size:12px;font-family:var(--mono);padding:1px 8px;border-radius:10px;border:1px dashed var(--vscode-input-border,var(--border));background:none;color:var(--vscode-foreground);cursor:pointer}
.suggest:hover{border-style:solid;background:var(--vscode-list-hoverBackground)}
.suggest .req{margin-left:2px}
.link-btn{font:inherit;background:none;border:none;color:var(--vscode-textLink-foreground);cursor:pointer;display:inline-flex;align-items:center;gap:4px;padding:2px 0}
.note{padding:10px 12px;color:var(--muted);display:flex;gap:8px;align-items:flex-start}
.schema{white-space:nowrap;display:inline-flex;align-items:center;gap:4px;font-size:11px;text-transform:none;letter-spacing:0;color:var(--muted)}
.draft input{border-style:dashed}
`;

/** The form page. `state` is the first render; later states arrive as messages. */
export function renderFormHtml(a: WebviewAssets, state: FormState): string {
    const nonce = makeNonce();
    return `<!DOCTYPE html>
<html lang="en"><head>${pageHead(a, nonce, FORM_CSS, 'Request form')}</head><body>
<div id="app"></div>
<datalist id="header-names">${COMMON_HEADERS.map((h) => `<option value="${esc(h)}">`).join('')}</datalist>
<datalist id="content-types">${CONTENT_TYPES.map((h) => `<option value="${esc(h)}">`).join('')}</datalist>
<datalist id="variables"></datalist>
<script nonce="${nonce}" id="initial" type="application/json">${JSON.stringify(state).replace(/</g, '\\u003c')}</script>
<script nonce="${nonce}">${FORM_SCRIPT.replace(/__ICON_(\w+)__/g, (_m, n: string) => icon(n.replace(/_/g, '-')))}</script>
</body></html>`;
}

const COMMON_HEADERS = ['Accept', 'Accept-Encoding', 'Accept-Language', 'Authorization', 'Cache-Control', 'Content-Type', 'Cookie',
    'If-Match', 'If-None-Match', 'Idempotency-Key', 'Origin', 'Referer', 'User-Agent', 'X-API-Key', 'X-Request-ID'];
const CONTENT_TYPES = ['application/json', 'application/octet-stream', 'application/pdf', 'application/xml', 'image/gif', 'image/jpeg',
    'image/png', 'image/svg+xml', 'text/csv', 'text/html', 'text/plain'];

/** Labels shared with the extension's tests. */
export const KIND_TITLES: Record<FormKind, string> = { headers: 'Headers', query: 'Query parameters', form: 'Form', multipart: 'Multipart' };

/**
 * Webview script. Renders the state into cards of rows; edits post `op` messages after a
 * short pause. While a field is being typed in, its text wins over the state coming back,
 * so the caret never jumps. A row only reaches the file once it has a name.
 */
const FORM_SCRIPT = `
const vscode = acquireVsCodeApi();
const app = document.getElementById('app');
let state = JSON.parse(document.getElementById('initial').textContent);
const drafts = { headers: [], query: [], form: [], multipart: [] };
let bodyKind = null; // the body tab picked while the request has no form body yet
const pending = new Map(); // key -> timer
let focusAfter = null;
const TITLES = ${JSON.stringify(KIND_TITLES)};

const h = (tag, attrs = {}, ...kids) => {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'html') el.innerHTML = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
  for (const k of kids.flat()) if (k !== null && k !== undefined && k !== false) el.append(k);
  return el;
};
const ic = (name) => { const i = document.createElement('i'); i.className = 'codicon codicon-' + name; i.setAttribute('aria-hidden', 'true'); return i; };
const post = (msg) => vscode.postMessage(msg);

function schemaFor(kind) {
  const s = state.schemas || {};
  if (kind === 'form' || kind === 'multipart') return s[kind] || null;
  if (kind === 'query' && s.query) {
    const properties = {}; const required = [];
    for (const p of s.query.params) { properties[p.name] = { ...(p.schema || {}), description: p.description }; if (p.required) required.push(p.name); }
    return { name: s.query.operation, properties, required, path: '' };
  }
  return null;
}
const isFileProp = (p) => p && (p.format === 'binary' || p.contentMediaType || (p.items && p.items.format === 'binary'));
function describe(p) {
  if (!p) return '';
  const t = Array.isArray(p.type) ? p.type.join(' | ') : (p.type || (p.enum ? 'enum' : ''));
  const parts = [t, p.format && p.format !== 'binary' ? p.format : '', isFileProp(p) ? 'file' : ''].filter(Boolean);
  const head = parts.join(' · ');
  return p.description ? (head ? head + ' — ' : '') + p.description : head;
}
function placeholderFor(p) {
  if (!p) return 'value';
  if (p.example !== undefined) return String(p.example);
  if (p.default !== undefined) return String(p.default);
  if (p.format === 'email') return 'user@example.com';
  if (p.format === 'uri' || p.format === 'url') return 'https://example.com';
  if (p.format === 'date') return '2026-01-31';
  if (p.format === 'date-time') return '2026-01-31T12:00:00Z';
  if (p.type === 'integer' || p.type === 'number') return '0';
  return 'value';
}

function schedule(key, fn, delay = 250) {
  clearTimeout(pending.get(key));
  pending.set(key, setTimeout(() => { pending.delete(key); fn(); }, delay));
}

function rowOp(kind, index, row) {
  return { op: 'set', kind, index, name: row.name, value: row.value, file: !!row.file, contentType: row.contentType || '' };
}

function valueControl(kind, index, row, prop, key, onValue) {
  const enumVals = prop && (prop.enum || (prop.type === 'boolean' ? [true, false] : null));
  const isTemplate = /\\{\\{/.test(row.value);
  if (enumVals && !isTemplate && !row.file) {
    const sel = h('select', { 'data-key': key + ':value', 'aria-label': row.name + ' value', onchange: (e) => onValue(e.target.value, true) });
    const vals = enumVals.map(String);
    if (!vals.includes(row.value)) sel.append(h('option', { value: row.value }, row.value === '' ? '— pick —' : row.value));
    for (const v of vals) sel.append(h('option', { value: v, selected: v === row.value }, v));
    return sel;
  }
  return h('input', { type: 'text', value: row.value, placeholder: placeholderFor(prop), list: 'variables', spellcheck: 'false',
    'data-key': key + ':value', 'aria-label': (row.name || 'field') + ' value', oninput: (e) => onValue(e.target.value, false) });
}

function rowsCard(kind) {
  const form = state.form;
  const sec = form && form.sections[kind];
  const fields = sec ? sec.fields : [];
  const schema = schemaFor(kind);
  const props = (schema && schema.properties) || {};
  const required = (schema && schema.required) || [];
  const mp = kind === 'multipart';
  const grid = h('div', { class: 'rows' + (mp ? ' mp' : '') });
  const all = fields.map((f, i) => ({ ...f, index: i })).concat(drafts[kind].map((d, j) => ({ ...d, draft: j })));
  if (all.length) {
    grid.append(h('div', { class: 'hd' }, 'Name'));
    if (mp) grid.append(h('div', { class: 'hd' }, 'Type'));
    grid.append(h('div', { class: 'hd' }, mp ? 'Value' : 'Value'), h('div'));
  }
  for (const row of all) {
    const key = kind + ':' + (row.draft !== undefined ? 'd' + row.draft : row.index);
    const prop = props[row.name];
    const commit = () => {
      if (row.draft !== undefined) {
        if (!row.name.trim()) return;
        drafts[kind].splice(row.draft, 1);
        focusAfter = { key: kind + ':' + fields.length + ':' + (document.activeElement?.dataset.key?.split(':').pop() || 'name'), sel: document.activeElement?.selectionStart };
        post({ type: 'op', op: { op: 'add', kind, name: row.name, value: row.value, file: !!row.file, contentType: row.contentType || '' } });
      } else {
        if (!row.name.trim()) return;
        post({ type: 'op', op: rowOp(kind, row.index, row) });
      }
    };
    const onName = (v) => { row.name = v; if (row.draft !== undefined) drafts[kind][row.draft].name = v; schedule(key, commit, row.draft !== undefined ? 600 : 250); };
    const onValue = (v, now) => { row.value = v; if (row.draft !== undefined) drafts[kind][row.draft].value = v; now ? commit() : schedule(key, commit); };
    const nameIn = h('input', { type: 'text', value: row.name, placeholder: kind === 'headers' ? 'Header' : 'name', spellcheck: 'false',
      list: kind === 'headers' ? 'header-names' : undefined, 'data-key': key + ':name', 'aria-label': 'Name', oninput: (e) => onName(e.target.value) });
    const unknown = schema && row.name && !prop && schema.additionalProperties === false;
    const nameCell = h('div', { class: 'cell' + (row.draft !== undefined ? ' draft' : '') },
      h('div', { class: 'name-wrap' }, nameIn, required.includes(row.name) ? h('span', { class: 'req', title: 'Required by ' + schema.name }, '*') : h('span', { class: 'noreq' })),
      unknown ? h('div', { class: 'hint warn' }, 'Not in schema ' + schema.name) : null);
    grid.append(nameCell);
    if (mp) {
      grid.append(h('div', { class: 'cell' }, (() => {
        const sel = h('select', { 'data-key': key + ':type', 'aria-label': 'Type', onchange: (e) => { row.file = e.target.value === 'file'; if (row.draft !== undefined) drafts[kind][row.draft].file = row.file; commit(); render(); } },
          h('option', { value: 'text', selected: !row.file }, 'Text'), h('option', { value: 'file', selected: !!row.file }, 'File'));
        return sel;
      })()));
    }
    let valueCell;
    if (mp && row.file) {
      valueCell = h('div', { class: 'cell' }, h('div', { class: 'file' },
        h('input', { type: 'text', value: row.value, placeholder: 'path/to/file', spellcheck: 'false', 'data-key': key + ':value', 'aria-label': 'File path',
          oninput: (e) => onValue(e.target.value, false) }),
        row.draft === undefined ? h('button', { class: 'icon-btn', title: 'Choose a file…', onclick: () => post({ type: 'browse', kind, index: row.index, row: rowOp(kind, row.index, row) }) }, ic('folder-opened')) : null,
        h('input', { type: 'text', class: 'ct', value: row.contentType || '', placeholder: 'content type', list: 'content-types', 'data-key': key + ':ct', 'aria-label': 'Content type',
          oninput: (e) => { row.contentType = e.target.value; if (row.draft !== undefined) drafts[kind][row.draft].contentType = row.contentType; schedule(key, commit); } })),
        prop ? h('div', { class: 'hint', title: describe(prop) }, describe(prop)) : null);
    } else {
      valueCell = h('div', { class: 'cell' }, valueControl(kind, row.index, row, prop, key, onValue), prop ? h('div', { class: 'hint', title: describe(prop) }, describe(prop)) : null);
    }
    grid.append(valueCell);
    grid.append(h('button', { class: 'icon-btn', title: 'Remove', 'aria-label': 'Remove ' + (row.name || 'row'), onclick: () => {
      clearTimeout(pending.get(key)); pending.delete(key);
      if (row.draft !== undefined) { drafts[kind].splice(row.draft, 1); render(); }
      else post({ type: 'op', op: { op: 'remove', kind, index: row.index } });
    } }, ic('trash')));
  }
  const adder = h('div', { class: 'adder' }, h('button', { class: 'link-btn', onclick: () => {
    drafts[kind].push({ name: '', value: '', file: false });
    focusAfter = { key: kind + ':d' + (drafts[kind].length - 1) + ':name' };
    render();
  } }, ic('add'), 'Add'));
  const written = new Set(all.map((r) => r.name));
  const missing = Object.keys(props).filter((n) => !written.has(n)).sort((x, y) => Number(required.includes(y)) - Number(required.includes(x)));
  for (const n of missing) {
    const p = props[n];
    adder.append(h('button', { class: 'suggest', title: describe(p) || 'From ' + schema.name, onclick: () => {
      const enumFirst = p.enum && p.enum.length ? String(p.enum[0]) : (p.default !== undefined ? String(p.default) : '');
      focusAfter = { key: kind + ':' + fields.length + ':value' };
      post({ type: 'op', op: { op: 'add', kind, name: n, value: enumFirst, file: mp && !!isFileProp(p), contentType: '' } });
    } }, '+ ' + n, required.includes(n) ? h('span', { class: 'req' }, '*') : null));
  }
  return { grid, adder, count: fields.length, schema };
}

function card(kind, extraHead) {
  const { grid, adder, count, schema } = rowsCard(kind);
  const head = h('h3', {}, extraHead || TITLES[kind], count ? h('span', { class: 'badge' }, String(count)) : null, h('span', { class: 'grow' }),
    schema && schema.name ? h('span', { class: 'schema', title: schema.path || '' }, ic('symbol-structure'), schema.path ? h('a', { onclick: () => post({ type: 'openSchema', path: schema.path }) }, schema.name) : schema.name) : null);
  return h('div', { class: 'card', 'data-kind': kind }, head, grid, adder);
}

function bodyCard() {
  const form = state.form;
  const has = (k) => form.sections[k] && form.sections[k].fields.length;
  const current = has('multipart') ? 'multipart' : has('form') ? 'form' : (bodyKind || 'none');
  if (form.otherBody && current === 'none') {
    return h('div', { class: 'card' }, h('h3', {}, 'Body'), h('div', { class: 'note' }, ic('info'),
      h('span', {}, 'This request sends a ' + form.otherBody + ' body. ', h('a', { onclick: () => post({ type: 'reveal', line: form.line }) }, 'Edit it in the .hurl file'), '.')));
  }
  const seg = h('div', { class: 'seg', role: 'tablist' });
  for (const [k, label] of [['none', 'None'], ['form', 'Form'], ['multipart', 'Multipart']]) {
    seg.append(h('button', { class: k === current ? 'on' : '', title: k === 'none' && current !== 'none' ? 'Remove the fields to send no body' : '', onclick: () => {
      if (k === current) return;
      if (k === 'none') { if (!has('form') && !has('multipart')) { bodyKind = null; render(); } return; }
      if (has('form') || has('multipart')) post({ type: 'op', op: { op: 'convert', from: current, to: k } });
      else { bodyKind = k; drafts.form = []; drafts.multipart = []; render(); }
    } }, label));
  }
  if (current === 'none') {
    const json = state.schemas && state.schemas.json;
    return h('div', { class: 'card' }, h('h3', {}, 'Body', h('span', { class: 'grow' }), seg),
      h('div', { class: 'note' }, json
        ? h('span', {}, h('button', { class: 'btn', title: 'Writes the body into the .hurl file as a snippet: Tab moves through the fields', onclick: () => post({ type: 'insertJson' }) }, ic('json'), 'Insert JSON body from ' + json.name),
            ' or pick Form or Multipart to send fields.')
        : 'No body. Pick Form or Multipart to send fields.'));
  }
  const c = card(current, 'Body');
  c.querySelector('h3 .grow').after(seg);
  return c;
}

function render() {
  const active = document.activeElement;
  const keep = active && active.dataset && active.dataset.key ? { key: active.dataset.key, sel: active.selectionStart, end: active.selectionEnd, value: active.value } : null;
  app.textContent = '';
  const form = state.form;
  if (!form) {
    app.append(h('div', { class: 'empty' }, ic('symbol-field'), h('div', {}, 'Put the cursor in a request of a .hurl file to edit it here.')));
    return;
  }
  const methodCls = { GET: 'm-get', POST: 'm-post', PUT: 'm-put', PATCH: 'm-patch', DELETE: 'm-delete' }[form.method] || 'm-other';
  app.append(h('div', { class: 'summary' },
    h('div', { class: 'line1' }, h('span', { class: 'chip ' + methodCls }, form.method), h('span', { class: 'url grow', title: form.url }, form.url),
      h('button', { class: 'btn primary', title: 'Send this request (Ctrl+Enter in the editor)', onclick: () => post({ type: 'send' }) }, ic('play'), 'Send')),
    h('div', { class: 'sub' }, h('a', { onclick: () => post({ type: 'reveal', line: form.line }) }, ic('go-to-file'), ' ' + state.fileName + ':' + (form.line + 1)),
      h('span', { class: 'sync', title: 'Every change here is an edit of the .hurl file: Undo works there.' }, ic('sync'), 'Synced with the file'))));
  app.append(card('headers'), card('query'), bodyCard());
  const restore = focusAfter || keep;
  focusAfter = null;
  if (restore) {
    const el = app.querySelector('[data-key="' + restore.key + '"]');
    if (el) {
      if (keep && restore === keep && pending.size && el.value !== undefined && el.tagName === 'INPUT') el.value = keep.value;
      el.focus();
      if (el.setSelectionRange && restore.sel !== undefined && restore.sel !== null) try { el.setSelectionRange(restore.sel, restore.end ?? restore.sel); } catch {}
    }
  }
}

window.addEventListener('message', (e) => {
  const m = e.data;
  if (m.type === 'state') {
    const sameRequest = state.form && m.state.form && state.form.line === m.state.form.line && state.fileName === m.state.fileName;
    if (!sameRequest) { for (const k of Object.keys(drafts)) drafts[k] = []; bodyKind = null; }
    state = m.state;
    const vars = document.getElementById('variables');
    vars.textContent = '';
    for (const v of state.variables || []) vars.append(h('option', { value: '{{' + v + '}}' }));
    render();
  }
});
render();
`;
