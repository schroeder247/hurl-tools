/**
 * The variable editor's page: every variable the project sees, grouped by the place its
 * value comes from, each value an input that saves to that place. Renders from the
 * `VariablesState` the extension posts and posts back one message per change. Pure HTML,
 * no `vscode` import.
 */
import type { VariablesState } from './variablesModel';
import { esc, icon, makeNonce, pageHead, WebviewAssets } from './webviewKit';

/** Messages the page sends. Ids come from the state; a secret's value goes only this way. */
export type VariablesMessage =
    | { type: 'set'; id: string; value: string }
    | { type: 'delete' | 'rename' | 'open' | 'copy'; id: string }
    | { type: 'add'; target: string; name: string; value: string }
    | { type: 'project'; root: string }
    | { type: 'profile'; name: string }
    | { type: 'openBroken'; index: number }
    | { type: 'undo' | 'restart' };

export const VARIABLES_CSS = `
.top{position:sticky;top:0;z-index:2;background:var(--vscode-editor-background);border-bottom:1px solid var(--border);padding:10px 0;display:flex;flex-wrap:wrap;gap:8px 12px;align-items:center}
.top label{display:inline-flex;align-items:center;gap:6px;color:var(--muted);font-size:12px}
.top select{width:auto;max-width:200px}.top .search{flex:1 1 160px;min-width:120px}
.status{display:flex;gap:8px;align-items:center;min-height:24px;padding-top:8px;font-size:12px;color:var(--muted)}
.card>h3{cursor:default}.card>h3 button.fold{all:unset;cursor:pointer;display:inline-flex;align-items:center;gap:6px;color:var(--vscode-foreground)}
.card>h3 button.fold:focus-visible{outline:1px solid var(--vscode-focusBorder)}
.card>h3 .detail{text-transform:none;letter-spacing:0;font-weight:400;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;min-width:0}
.ro{display:inline-flex;align-items:center;gap:4px;text-transform:none;letter-spacing:0;font-weight:400;white-space:nowrap}
.why{padding:8px 12px 0;color:var(--muted);font-size:12px}
.list{padding:6px 0}
.row{display:grid;grid-template-columns:minmax(90px,1fr) minmax(120px,2.4fr) minmax(70px,110px) 108px;gap:4px 10px;align-items:center;padding:3px 12px}
.row:hover{background:var(--vscode-list-hoverBackground)}
.row>*{min-width:0}
.name{font-family:var(--mono);font-size:var(--vscode-editor-font-size);color:var(--vscode-symbolIcon-variableForeground,var(--vscode-foreground));overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.val{font-family:var(--mono);font-size:var(--vscode-editor-font-size);overflow:hidden;text-overflow:ellipsis;white-space:nowrap;padding:5px 7px}
.where{font-size:12px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--muted)}
.acts{display:flex;justify-content:flex-end;opacity:.35}.row:hover .acts,.row:focus-within .acts{opacity:1}
.other{padding-top:1px;padding-bottom:1px}.other .rel{padding-left:14px;font-size:12px;color:var(--muted);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.other input,.other textarea,.other .val{opacity:.75}.other input:focus,.other textarea:focus{opacity:1}
.note{grid-column:2/-1;font-size:12px;color:var(--muted)}.err{grid-column:2/-1;font-size:12px;color:var(--vscode-errorForeground,var(--ko))}
input[type=password],textarea{font:inherit;font-family:var(--mono);font-size:var(--vscode-editor-font-size);color:var(--vscode-input-foreground);background:var(--vscode-input-background);border:1px solid var(--vscode-input-border,transparent);border-radius:2px;padding:4px 6px;width:100%;min-width:0}
textarea{resize:vertical;display:block}textarea:focus-visible{outline:1px solid var(--vscode-focusBorder);outline-offset:-1px}
textarea.invalid,input[type=password].invalid{border-color:var(--vscode-inputValidation-errorBorder,var(--ko))}
.add{display:grid;grid-template-columns:minmax(90px,1fr) minmax(120px,2fr) minmax(120px,1fr) auto;gap:6px 10px;padding:10px 12px;align-items:center}
.add .err{grid-column:1/-1}.add .btns{display:flex;gap:6px}
@media (max-width:560px){.row{grid-template-columns:minmax(80px,1fr) minmax(100px,2fr) 82px}.row .where{display:none}.acts .icon-btn{width:20px}.add{grid-template-columns:1fr 1fr}}
`;

export function renderVariablesHtml(a: WebviewAssets, state: VariablesState | undefined): string {
    const nonce = makeNonce();
    return `<!DOCTYPE html>
<html lang="en"><head>${pageHead(a, nonce, VARIABLES_CSS, 'Hurl variables')}</head><body>
<div id="app"><div class="empty">${icon('loading')}<div>${esc('Reading variables…')}</div></div></div>
<script nonce="${nonce}" id="initial" type="application/json">${JSON.stringify(state ?? null).replace(/</g, '\\u003c')}</script>
<script nonce="${nonce}">${VARIABLES_SCRIPT}</script>
</body></html>`;
}

/**
 * Webview script. A value saves on Enter or when the field loses focus, Escape puts it
 * back. Text not saved yet survives a new state, and rendering waits while the mouse
 * button is down so a click that follows an edit still lands.
 */
const VARIABLES_SCRIPT = `
const vscode = acquireVsCodeApi();
const app = document.getElementById('app');
let state = JSON.parse(document.getElementById('initial').textContent);
const ui = Object.assign({ filter: '', folded: {} }, vscode.getState() || {});
const drafts = new Map(); // id -> text typed and not saved
const errors = new Map(); // id -> message
let adding = null; // { name, value, target, error }
let rendering = false, down = false, late = false, focusNext = null;

const h = (tag, attrs = {}, ...kids) => {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else el.setAttribute(k, v === true ? '' : v);
  }
  for (const k of kids.flat()) if (k !== null && k !== undefined && k !== false) el.append(k);
  return el;
};
const ic = (name) => h('i', { class: 'codicon codicon-' + name, 'aria-hidden': 'true' });
const post = (msg) => vscode.postMessage(msg);
const saveUi = () => vscode.setState(ui);

function valueField(c) {
  if (!c.editable) return h('div', { class: 'val', title: c.secret ? '' : c.value }, c.secret ? '••••••' : c.value);
  const draft = drafts.get(c.id);
  const long = !c.secret && (c.value.includes('\\n') || c.value.length > 160);
  const attrs = { 'data-key': 'v' + c.id, spellcheck: 'false', autocomplete: 'off', class: errors.has(c.id) ? 'invalid' : undefined,
    'aria-label': (c.secret ? 'Secret ' : 'Value of ') + c.name + ' in ' + c.whereFull, 'aria-invalid': errors.has(c.id) ? 'true' : undefined };
  const el = long ? h('textarea', { ...attrs, rows: String(Math.min(8, Math.max(2, c.value.split('\\n').length))) })
    : h('input', { ...attrs, type: c.secret ? 'password' : 'text', placeholder: c.secret ? (c.set ? '•••••• (type to replace)' : 'not set: type a value') : 'empty', title: c.secret ? undefined : c.value });
  el.value = draft !== undefined ? draft : c.value;
  const commit = () => {
    if (!drafts.has(c.id)) return;
    const v = drafts.get(c.id);
    if (v === c.value || (c.secret && v === '')) { drafts.delete(c.id); errors.delete(c.id); return; }
    post({ type: 'set', id: c.id, value: v });
  };
  el.addEventListener('input', () => { drafts.set(c.id, el.value); });
  el.addEventListener('blur', () => { if (!rendering) commit(); });
  el.addEventListener('keydown', (e) => {
    if (e.isComposing) return;
    if (e.key === 'Enter' && (!long || e.ctrlKey || e.metaKey)) { e.preventDefault(); commit(); }
    if (e.key === 'Escape') { drafts.delete(c.id); errors.delete(c.id); el.value = c.value; draw(); }
  });
  return el;
}

function actions(c, extra) {
  const b = (name, title, onclick) => h('button', { class: 'icon-btn', title, 'aria-label': title + ': ' + c.name, onclick }, ic(name));
  return h('div', { class: 'acts' },
    extra,
    c.canRename ? b('rename', 'Rename', () => post({ type: 'rename', id: c.id })) : null,
    c.canDelete ? b('trash', 'Delete from ' + c.whereFull, (e) => {
      // The row below slides under the pointer: the second click of a double-click is not for it.
      if (e.detail > 1) return;
      drafts.delete(c.id); post({ type: 'delete', id: c.id });
    }) : null);
}

const whereLink = (c) => h('div', { class: 'where', title: c.whereFull }, c.canOpen ? h('a', { href: '#', onclick: (e) => { e.preventDefault(); post({ type: 'open', id: c.id }); } }, c.where) : c.where);
const errorLine = (c) => errors.has(c.id) ? h('div', { class: 'err', role: 'alert' }, errors.get(c.id)) : null;

function relation(o) {
  if (o.relation === 'profile') return 'with profile ' + o.note;
  return o.relation === 'unused' ? 'not read by runs' : 'overridden';
}

function rowEls(r) {
  const copy = h('button', { class: 'icon-btn', title: 'Copy {{' + r.name + '}}', 'aria-label': 'Copy {{' + r.name + '}}', onclick: () => post({ type: 'copy', id: r.id }) }, ic('copy'));
  const over = r.canOverride ? h('button', { class: 'icon-btn', title: r.secret ? 'Set it in the keychain' : 'Set a value for this project', 'aria-label': 'Set ' + r.name + ' for this project',
    onclick: () => startAdd({ name: r.name, value: r.secret ? '' : r.value, secret: r.secret }) }, ic('add')) : null;
  return [
    h('div', { class: 'row', 'data-name': r.name }, h('div', { class: 'name', title: '{{' + r.name + '}}' }, r.name), valueField(r), whereLink(r), actions(r, [copy, over]), errorLine(r),
      r.inFiles.length ? h('div', { class: 'note' }, 'Also set by requests in ' + r.inFiles.join(', ')) : null),
    ...r.others.map((o) => h('div', { class: 'row other' }, h('div', { class: 'rel', title: relation(o) }, relation(o)), valueField(o), whereLink(o), actions(o), errorLine(o)))
  ];
}

function defaultTarget(secret) {
  if (secret) return state.targets.find((t) => t.secret).id;
  return ui.target && state.targets.some((t) => t.id === ui.target && !t.secret) ? ui.target : state.targets[0].id;
}
function startAdd(from) {
  adding = { name: from ? from.name : '', value: from ? from.value : '', target: defaultTarget(from && from.secret), error: '' };
  focusNext = from ? 'add-value' : 'add-name';
  draw();
  window.scrollTo(0, 0);
}
function addCard() {
  const secret = state.targets.find((t) => t.id === adding.target)?.secret;
  const submit = () => { if (!adding) return; adding.error = ''; post({ type: 'add', target: adding.target, name: adding.name.trim(), value: adding.value }); };
  const keys = (e) => { if (e.isComposing) return; if (e.key === 'Enter') { e.preventDefault(); submit(); } if (e.key === 'Escape') { adding = null; draw(); } };
  const name = h('input', { type: 'text', placeholder: 'name', 'aria-label': 'Name', 'data-key': 'add-name', spellcheck: 'false', onkeydown: keys, oninput: (e) => { adding.name = e.target.value; } });
  name.value = adding.name;
  const value = h('input', { type: secret ? 'password' : 'text', placeholder: 'value', 'aria-label': 'Value', autocomplete: 'off', 'data-key': 'add-value', spellcheck: 'false', onkeydown: keys, oninput: (e) => { adding.value = e.target.value; } });
  value.value = adding.value;
  const select = h('select', { 'aria-label': 'Where to save it', title: 'Where to save it', 'data-key': 'add-target', onchange: (e) => { adding.target = e.target.value; ui.target = e.target.value; saveUi(); draw(); } });
  const groups = new Map();
  for (const t of state.targets) {
    if (!groups.has(t.group)) { const g = h('optgroup', { label: t.group }); groups.set(t.group, g); select.append(g); }
    groups.get(t.group).append(h('option', { value: t.id, selected: t.id === adding.target }, t.label));
  }
  return h('div', { class: 'card', id: 'add' }, h('h3', {}, 'New variable'),
    h('div', { class: 'add' }, name, value, select,
      h('div', { class: 'btns' }, h('button', { class: 'btn primary', onclick: submit }, 'Add'), h('button', { class: 'btn', onclick: () => { adding = null; draw(); } }, 'Cancel')),
      adding.error ? h('div', { class: 'err', role: 'alert' }, adding.error) : null));
}

function matches(r, q) {
  return !q || [r, ...r.others].some((c) => c.name.toLowerCase().includes(q) || c.value.toLowerCase().includes(q) || c.whereFull.toLowerCase().includes(q));
}

function groupCard(g, q) {
  const rows = g.rows.filter((r) => matches(r, q));
  if (!rows.length) return null;
  const folded = !q && (ui.folded[g.id] ?? !!g.collapsed);
  const head = h('h3', {}, h('button', { class: 'fold', 'data-key': 'g' + g.id, 'aria-expanded': String(!folded), onclick: () => { ui.folded[g.id] = !folded; saveUi(); draw(); } },
      ic(folded ? 'chevron-right' : 'chevron-down'), ic(g.icon), g.title),
    h('span', { class: 'badge' }, String(rows.length)), h('span', { class: 'detail grow', title: g.detail }, g.detail),
    g.readOnly ? h('span', { class: 'ro', title: g.readOnly }, ic('lock'), 'Read-only') : null);
  return h('div', { class: 'card', 'data-group': g.id }, head, folded ? null : [g.readOnly ? h('div', { class: 'why' }, g.readOnly) : null, h('div', { class: 'list' }, rows.flatMap(rowEls))]);
}

function groupsArea() {
  const area = h('div', { id: 'groups' });
  const q = ui.filter.trim().toLowerCase();
  const cards = state.groups.map((g) => groupCard(g, q)).filter(Boolean);
  if (cards.length) area.append(...cards);
  else area.append(h('div', { class: 'empty' }, ic('symbol-variable'), h('div', {}, q ? 'No variable matches "' + ui.filter + '".' : 'No variables yet. Add one and use it as {{name}} in a request.')));
  return area;
}

function page() {
  if (!state) return [h('div', { class: 'empty' }, ic('loading'), h('div', {}, 'Reading variables…'))];
  if (state.offline) return [h('div', { class: 'empty' }, ic('debug-disconnect'), h('div', {}, 'The Hurl language server isn\\'t running, so the values in use can\\'t be worked out.'),
    h('button', { class: 'btn primary', onclick: () => post({ type: 'restart' }) }, 'Restart Language Server'))];
  if (!state.root) return [h('div', { class: 'empty' }, ic('folder-library'), h('div', {}, 'No Hurl project here yet. A project is a folder with .hurl/ in it.'))];
  const project = h('select', { 'data-key': 'project', 'aria-label': 'Project', onchange: (e) => { drafts.clear(); errors.clear(); adding = null; post({ type: 'project', root: e.target.value }); } },
    state.projects.map((p) => h('option', { value: p.root, selected: p.root === state.root, title: p.root }, p.label)));
  const profile = h('select', { 'data-key': 'profile', 'aria-label': 'Profile', title: 'The profile this project\\'s runs use', onchange: (e) => post({ type: 'profile', name: e.target.value }) },
    h('option', { value: '' }, 'default'), state.profiles.map((p) => h('option', { value: p, selected: p === state.profile }, p)));
  const search = h('input', { type: 'text', class: 'search', placeholder: 'Filter variables', 'aria-label': 'Filter variables', 'data-key': 'filter', spellcheck: 'false',
    oninput: (e) => { ui.filter = e.target.value; saveUi(); draw(); } });
  search.value = ui.filter;
  return [
    h('div', { class: 'top' }, state.projects.length > 1 ? h('label', {}, 'Project', project) : null, state.profiles.length ? h('label', {}, 'Profile', profile) : null, search,
      h('button', { class: 'btn primary', 'data-key': 'add', onclick: () => startAdd() }, ic('add'), 'Add Variable')),
    h('div', { class: 'status', role: 'status' }, state.lastChange ? [h('span', {}, state.lastChange), h('a', { href: '#', 'data-key': 'undo', onclick: (e) => { e.preventDefault(); post({ type: 'undo' }); } }, 'Undo')]
      : h('span', {}, 'Values save to the file they come from.')),
    ...state.broken.map((f, i) => h('div', { class: 'banner warn' }, ic('warning'), h('div', {}, f + ' has a syntax error, so its values are missing here. ', h('a', { href: '#', onclick: (e) => { e.preventDefault(); post({ type: 'openBroken', index: i }); } }, 'Open it')))),
    adding ? addCard() : null,
    groupsArea()
  ].filter(Boolean);
}

function draw() {
  const active = document.activeElement;
  const keep = active && active.dataset && active.dataset.key ? { key: active.dataset.key, start: active.selectionStart, end: active.selectionEnd } : null;
  const y = window.scrollY;
  rendering = true;
  app.replaceChildren(...page());
  const key = focusNext || (keep && keep.key);
  const el = key && [...app.querySelectorAll('[data-key]')].find((e) => e.dataset.key === key);
  if (el) {
    el.focus({ preventScroll: !focusNext });
    if (keep && !focusNext && el.setSelectionRange && keep.start !== null && keep.start !== undefined) try { el.setSelectionRange(keep.start, keep.end); } catch {}
  }
  if (!focusNext) window.scrollTo(0, y);
  focusNext = null;
  rendering = false;
}
function redraw() { if (down) late = true; else draw(); }

window.addEventListener('pointerdown', () => { down = true; }, true);
const up = () => setTimeout(() => { down = false; if (late) { late = false; draw(); } }, 0);
window.addEventListener('pointerup', up, true);
window.addEventListener('pointercancel', up, true);
window.addEventListener('blur', up);

window.addEventListener('message', (e) => {
  const m = e.data;
  if (m.type === 'state') {
    if (state && state.root !== m.state.root) { drafts.clear(); errors.clear(); adding = null; }
    state = m.state;
  } else if (m.type === 'saved') {
    // Typed on since it was sent: keep that text.
    if (drafts.get(m.id) === m.value) drafts.delete(m.id);
    errors.delete(m.id);
    state = m.state;
  } else if (m.type === 'added') {
    adding = null; state = m.state; focusNext = 'add';
  } else if (m.type === 'error') {
    if (m.id) errors.set(m.id, m.message);
    else if (adding) adding.error = m.message;
  } else return;
  redraw();
});
if (state) draw();
`;
