/**
 * The settings page: every setting of `.hurl/settings.json` with a control, by section, for
 * the place picked at the top (the project, a level above, or a profile). It renders from the
 * `SettingsState` the extension posts and posts back one message per change. Pure HTML, no
 * `vscode` import.
 */
import type { SettingsState } from './settingsModel';
import { esc, icon, makeNonce, pageHead, WebviewAssets } from './webviewKit';

/** Messages the page sends. A place is an id of `SettingsState.places`. */
export type SettingsMessage =
    | { type: 'set'; key: string; place: string; value: unknown }
    | { type: 'reset'; key: string; place: string }
    /** Opens settings.json, at the setting when the place has it. */
    | { type: 'open'; key?: string; place: string }
    | { type: 'project'; root: string }
    | { type: 'profile'; name: string }
    | { type: 'openBroken'; index: number }
    | { type: 'secret'; name: string }
    | { type: 'undo' | 'retry' | 'trust' | 'settingsFile' | 'editorSettings' | 'variables' | 'addProfile' | 'sync' | 'auth' };

export const SETTINGS_CSS = `
.top{position:sticky;top:0;z-index:2;background:var(--vscode-editor-background);padding:10px 0 0}
.bar{display:flex;flex-wrap:wrap;gap:8px 12px;align-items:center}
.bar label{display:inline-flex;align-items:center;gap:6px;color:var(--muted);font-size:12px;white-space:nowrap}
.bar select{width:auto;max-width:200px}.bar .search{flex:1 1 200px;min-width:140px}
.places{display:flex;align-items:flex-end;border-bottom:1px solid var(--border);margin-top:8px;gap:8px}
.places .tabs{border-bottom:none;flex:1;min-width:0}.places .tabs button{text-transform:none;letter-spacing:0;font-size:12px}
.places .file{padding:0 0 6px;white-space:nowrap;font-size:12px}
.status{display:flex;gap:8px;align-items:center;min-height:22px;padding-top:6px;font-size:12px;color:var(--muted)}
.cols{display:grid;grid-template-columns:170px minmax(0,1fr);gap:24px;max-width:1080px}
nav{position:sticky;top:calc(var(--top,110px) + 8px);align-self:start;max-height:calc(100vh - var(--top,110px) - 16px);overflow:auto;padding-top:12px}
nav a{display:flex;justify-content:space-between;gap:8px;padding:3px 8px;color:var(--vscode-foreground);opacity:.8;border-radius:3px}
nav a:hover{text-decoration:none;background:var(--vscode-list-hoverBackground)}nav a.on{opacity:1;font-weight:600;background:var(--vscode-list-inactiveSelectionBackground)}
nav .n{color:var(--muted);font-weight:400;font-size:12px}
section{scroll-margin-top:calc(var(--top,110px) + 4px)}
h2{font-size:1.5em;font-weight:600;margin:20px 0 4px 14px}h3.group{font-size:1.1em;font-weight:600;margin:18px 0 2px 14px}
.links{margin:4px 0 6px 14px}
.set{padding:10px 14px 12px;border-left:2px solid transparent;scroll-margin-top:calc(var(--top,110px) + 30px)}
.set:hover,.set:focus-within{background:var(--vscode-settings-rowHoverBackground,var(--vscode-list-hoverBackground))}
.set.here{border-left-color:var(--vscode-settings-modifiedItemIndicator,var(--info))}
.set.found{outline:1px solid var(--vscode-focusBorder)}
.head{display:flex;align-items:center;gap:8px;min-height:22px}.head .t{font-weight:600}.head code{color:var(--muted);font-size:12px;overflow:hidden;text-overflow:ellipsis}
/* High contrast themes give code a background that the muted color can't be read on. */
[class*="vscode-high-contrast"] .head code{color:var(--vscode-textPreformat-foreground,var(--vscode-foreground))}
.head .acts{margin-left:auto;display:flex;opacity:0}.set:hover .acts,.set:focus-within .acts,.set.here .acts{opacity:1}.head .icon-btn{width:22px;height:22px}
.desc{margin:2px 0 6px;max-width:70ch;overflow-wrap:anywhere}
label.check{display:flex;gap:9px;align-items:flex-start;max-width:72ch;margin:2px 0;cursor:pointer}label.check input{margin:2px 0 0;width:16px;height:16px;flex:none;accent-color:var(--vscode-button-background)}
.ctl{display:flex;gap:6px;max-width:420px;align-items:center}.ctl select{max-width:240px}.ctl input.num{max-width:140px}.ctl .how{flex:0 0 150px}
.inherited input:not(:focus),.inherited textarea:not(:focus),.inherited select:not(:focus){color:var(--muted)}
textarea,input[type=password]{font:inherit;font-family:var(--mono);font-size:var(--vscode-editor-font-size);color:var(--vscode-input-foreground);background:var(--vscode-input-background);border:1px solid var(--vscode-input-border,transparent);border-radius:2px;padding:4px 6px;width:100%;min-width:0}
textarea{resize:vertical;display:block}textarea:focus-visible{outline:1px solid var(--vscode-focusBorder);outline-offset:-1px}
input,textarea,select{border-color:var(--vscode-settings-textInputBorder,var(--vscode-input-border,var(--border)))!important}
.invalid{border-color:var(--vscode-inputValidation-errorBorder,var(--ko))!important}
.note{font-size:12px;color:var(--muted);margin-top:5px;max-width:80ch;overflow-wrap:anywhere}.note.warn{color:var(--warn)}.err{font-size:12px;color:var(--vscode-errorForeground,var(--ko));margin-top:5px}
@media (max-width:640px){.cols{grid-template-columns:minmax(0,1fr)}nav{display:none}}
`;

export function renderSettingsHtml(a: WebviewAssets, state: SettingsState | undefined): string {
    const nonce = makeNonce();
    return `<!DOCTYPE html>
<html lang="en"><head>${pageHead(a, nonce, SETTINGS_CSS, 'Hurl settings')}</head><body>
<div id="app"><div class="empty">${icon('loading')}<div>${esc('Reading settings…')}</div></div></div>
<script nonce="${nonce}" id="initial" type="application/json">${JSON.stringify(state ?? null).replace(/</g, '\\u003c')}</script>
<script nonce="${nonce}">${SETTINGS_SCRIPT}</script>
</body></html>`;
}

/**
 * Webview script. A box saves on Enter or when it loses focus, and Escape puts it back.
 * Text not saved yet survives a new state, and drawing waits while the mouse button is down
 * so that a click after an edit still lands.
 */
const SETTINGS_SCRIPT = `
const vscode = acquireVsCodeApi();
const app = document.getElementById('app');
let state = JSON.parse(document.getElementById('initial').textContent), problem = '', untrusted = false;
const ui = Object.assign({ filter: '', changed: false, place: '0:' }, vscode.getState() || {});
const drafts = new Map(); // setting key -> { text, how }
const errors = new Map(); // setting key -> message
let drawing = false, down = false, late = false, reveal = null;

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
const link = (text, msg, title) => h('a', { href: '#', title, onclick: (e) => { e.preventDefault(); post(msg); } }, text);
// \`code\` in descriptions.
const prose = (text) => text.split(/(\`[^\`]+\`)/).map((p) => /^\`.+\`$/.test(p) ? h('code', {}, p.slice(1, -1)) : p);
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const lines = (v) => Array.isArray(v) ? v : v === undefined || v === null ? [] : [v];

const here = () => Math.max(0, state.places.findIndex((p) => p.id === ui.place));
const layer = () => state.layers[here()];
/** The settings below the picked place, strongest first: what holds when it sets nothing. */
function below(s) {
  const l = layer();
  return s.set.filter((e) => {
    const o = state.layers[e.layer];
    return l.profile !== undefined ? (o.profile === l.profile && o.level > l.level) || o.profile === undefined : o.profile === undefined && o.level > l.level;
  });
}
const own = (s) => s.set.find((e) => e.layer === here());
function seen(s) {
  const o = own(s), b = below(s)[0];
  return o ? { ...o, own: true } : b ? { ...b, own: false } : { value: s.default, own: false, isDefault: true };
}
function show(v, hidden) {
  if (hidden) return 'a hidden value';
  if (v && typeof v === 'object' && !Array.isArray(v)) return v.secret ? 'secret ' + v.secret : v.env ? 'environment variable ' + v.env : JSON.stringify(v);
  return Array.isArray(v) ? v.join(', ') : String(v);
}
const authValue = (key) => { const s = state.settings.find((x) => x.key === key); return s && seen(s).value; };
const authMethod = () => authValue('auth.method');
const usedByAuth = (s) => !s.methods || s.methods.includes(authMethod()) || s.methods.includes(authMethod() + ' ' + authValue('auth.flow'));

function applies(s) {
  if (layer().profile !== undefined && !s.profilePath) return false;
  if (own(s)) return true;
  if (s.section === 'auth' && s.key !== 'auth.method') {
    const m = authMethod();
    if (!m || m === 'none') return false;
    return usedByAuth(s);
  }
  return true;
}
function matches(s) {
  if (ui.changed && !own(s)) return false;
  const words = ui.filter.trim().toLowerCase().split(/\\s+/).filter(Boolean);
  const section = state.sections.find((x) => x.id === s.section).title;
  const hay = [s.key, s.title, s.description, s.group || '', section, (s.enum || []).join(' ')].join(' ').toLowerCase();
  return words.every((w) => hay.includes(w));
}

function save(s, value) {
  errors.delete(s.key);
  post({ type: 'set', key: s.key, place: state.places[here()].id, value });
}

/** A text box that saves when left; \`read\` turns its text into the value. */
function box(s, v, tag, attrs, text, read) {
  const draft = drafts.get(s.key);
  const el = h(tag, { 'data-key': 'v' + s.key, 'aria-label': s.title, spellcheck: 'false', autocomplete: 'off', 'aria-invalid': errors.has(s.key) ? 'true' : undefined, ...attrs,
    class: [attrs.class, errors.has(s.key) ? 'invalid' : ''].filter(Boolean).join(' ') || undefined });
  const shown = v.own || tag === 'textarea' ? text : '';
  el.value = draft && draft.text !== undefined ? draft.text : shown;
  const commit = () => {
    const d = drafts.get(s.key);
    if (!d || d.text === undefined) return;
    if (d.text.trim() === '' && !v.own) { drafts.delete(s.key); errors.delete(s.key); redraw(); return; }
    if (d.text === shown && !d.how) { drafts.delete(s.key); errors.delete(s.key); redraw(); return; }
    if (d.text.trim() === '' && v.own) { drafts.delete(s.key); errors.delete(s.key); post({ type: 'reset', key: s.key, place: state.places[here()].id }); return; }
    // Enter saves, and so would leaving the box right after.
    if (d.sent === d.text) return;
    d.sent = d.text;
    save(s, read(d.text));
  };
  el.addEventListener('input', () => { drafts.set(s.key, { ...drafts.get(s.key), text: el.value, sent: undefined }); });
  el.addEventListener('blur', () => { if (!drawing) commit(); });
  el.addEventListener('keydown', (e) => {
    if (e.isComposing) return;
    if (e.key === 'Enter' && (tag !== 'textarea' || e.ctrlKey || e.metaKey)) { e.preventDefault(); commit(); }
    if (e.key === 'Escape') { drafts.delete(s.key); errors.delete(s.key); draw(); }
  });
  return el;
}

function control(s, v) {
  const hint = v.isDefault ? (s.default !== undefined ? String(s.default) : s.example ? 'for example ' + s.example.split('\\n')[0] : 'not set') : show(v.value, v.hidden);
  switch (s.kind) {
    case 'boolean':
      return h('label', { class: 'check' }, h('input', { type: 'checkbox', 'data-key': 'v' + s.key, 'aria-label': s.title, checked: v.value === true, onchange: (e) => save(s, e.target.checked) }), h('span', {}, prose(s.description)));
    case 'enum': {
      const notes = s.enumDescriptions || [];
      const el = h('select', { 'data-key': 'v' + s.key, 'aria-label': s.title, onchange: (e) => e.target.value === '' ? post({ type: 'reset', key: s.key, place: state.places[here()].id }) : save(s, e.target.value) },
        s.default === undefined && v.isDefault ? h('option', { value: '', selected: true }, 'not set') : null,
        s.enum.map((o) => h('option', { value: o, selected: v.value === o }, o + (s.default === o ? ' (default)' : ''))));
      const i = s.enum.indexOf(v.value);
      return h('div', {}, h('div', { class: 'ctl' }, el), notes[i] ? h('div', { class: 'note' }, notes[i]) : null);
    }
    case 'integer': case 'number':
      return h('div', { class: 'ctl' }, box(s, v, 'input', { type: 'text', inputmode: 'numeric', class: 'num', placeholder: hint }, v.own ? String(v.value) : '', (t) => /^-?\\d+(\\.\\d+)?$/.test(t.trim()) ? Number(t) : t));
    case 'string':
      return h('div', { class: 'ctl' }, box(s, v, 'input', v.hidden && v.own ? { type: 'password', placeholder: 'set in the file: type to replace' } : { type: s.sensitive ? 'password' : 'text', placeholder: hint }, v.own && !v.hidden ? String(v.value) : '', (t) => t));
    case 'list': {
      const text = v.own ? lines(v.value).join('\\n') : '';
      return h('div', { class: 'ctl' }, box(s, v, 'textarea', { rows: String(Math.min(10, Math.max(2, text.split('\\n').length))), placeholder: 'one per line' + (v.isDefault ? s.example ? ', for example\\n' + s.example : '' : '\\n' + lines(v.value).join('\\n')) }, text,
        (t) => t.split('\\n').map((x) => x.trim()).filter(Boolean)));
    }
    case 'credential': {
      const isRef = v.own && v.value && typeof v.value === 'object';
      const d = drafts.get(s.key);
      const how = d && d.how || (isRef ? (v.value.secret !== undefined ? 'secret' : 'env') : v.own ? 'text' : s.sensitive ? 'secret' : 'text');
      const text = isRef ? (v.value.secret ?? v.value.env) : v.own && !v.hidden ? String(v.value) : '';
      const pick = h('select', { class: 'how', 'data-key': 'h' + s.key, 'aria-label': 'Kind of ' + s.title, onchange: (e) => { drafts.set(s.key, { ...(isRef || !v.own ? drafts.get(s.key) : { text: '' }), how: e.target.value }); draw(); } },
        [['secret', 'Keychain secret'], ['env', 'Environment variable'], ['text', 'Text or {{variable}}']].map(([id, label]) => h('option', { value: id, selected: id === how }, label)));
      const typed = how === 'text' && s.sensitive;
      const input = box(s, v, 'input', { type: 'text', placeholder: how === 'secret' ? 'secret name' : how === 'env' ? 'VARIABLE_NAME' : v.hidden && v.own ? 'set in the file: type to replace' : typed ? '{{variable}}' : hint }, text, (t) => how === 'text' ? t : { [how]: t.trim() });
      return h('div', {}, h('div', { class: 'ctl' }, pick, input),
        isRef && v.value.secret !== undefined ? h('div', { class: 'note' }, link('Set the value of ' + v.value.secret, { type: 'secret', name: v.value.secret }), ' in your keychain. It never goes in the file.') : null,
        typed && v.own && v.hidden ? h('div', { class: 'note warn' }, 'This is written in settings.json in plain text, which Git commits. Use a keychain secret instead.') : null);
    }
    default: {
      const names = v.isDefault ? [] : Array.isArray(v.value) ? v.value.map((x) => x && x.name || String(x)) : Object.keys(v.value || {});
      const place = state.places[here()].id;
      const more = s.key === 'variables.inline' ? link('Edit Variables', { type: 'variables' }) : s.key === 'profiles' ? link('Add Profile…', { type: 'addProfile' })
        : s.key === 'sync.sources' ? link('Pull from OpenAPI/Swagger…', { type: 'sync' }) : null;
      return h('div', {}, names.length ? h('div', { class: 'val mono' }, names.join(', ')) : null,
        h('div', { class: 'note' }, more, more ? ' or ' : null, link(more ? 'edit it in settings.json' : 'Edit in settings.json', { type: 'open', key: s.key, place })));
    }
  }
}

function notes(s, v) {
  const out = [];
  const at = (e) => link(state.places[e.layer].label, { type: 'open', key: s.key, place: state.places[e.layer].id }, state.places[e.layer].file);
  const text = (e) => ' (' + show(e.value, e.hidden) + ')';
  if (!v.own && !v.isDefault) out.push(h('div', { class: 'note' }, 'From ', at(v), '.'));
  if (v.own && s.addsUp && below(s).length) out.push(h('div', { class: 'note' }, 'Runs after the ones of ', at(below(s)[0]), text(below(s)[0]), '.'));
  // Something stronger than the picked place decides what runs use.
  const used = s.from !== undefined && !s.addsUp ? s.set.find((e) => e.layer === s.from) : null;
  if (used && v.own && layer().active && used.layer < here()) out.push(h('div', { class: 'note warn' }, 'Runs use the value of ', at(used), text(used), ' now.'));
  const others = s.set.filter((e) => e.layer !== here() && e !== used && state.layers[e.layer].profile !== undefined && state.layers[e.layer].profile !== layer().profile);
  if (others.length) out.push(h('div', { class: 'note' }, 'Also set in ', others.flatMap((e, i) => [i ? ', ' : '', at(e), text(e)]), '.'));
  if (v.own && !usedByAuth(s)) out.push(h('div', { class: 'note' }, 'Not used by the method ' + (authMethod() || 'none') + (authMethod() === 'oauth2' ? ' with the flow ' + authValue('auth.flow') : '') + '.'));
  return out;
}

function row(s) {
  const v = seen(s), place = state.places[here()].id;
  return h('div', { class: 'set' + (v.own ? ' here' : v.isDefault ? '' : ' inherited') + (reveal === s.key ? ' found' : ''), 'data-setting': s.key },
    h('div', { class: 'head' }, h('span', { class: 't' }, s.title), h('code', {}, s.key),
      h('div', { class: 'acts' },
        v.own && s.kind !== 'object' && s.kind !== 'map' ? h('button', { class: 'icon-btn', 'data-key': 'r' + s.key, title: 'Reset: remove it from ' + state.places[here()].file, 'aria-label': 'Reset ' + s.title,
          onclick: (e) => { if (e.detail > 1) return; drafts.delete(s.key); errors.delete(s.key); post({ type: 'reset', key: s.key, place }); } }, ic('discard')) : null,
        h('button', { class: 'icon-btn', title: v.own ? 'Go to it in settings.json' : 'Open settings.json', 'aria-label': 'Open ' + s.key + ' in settings.json', onclick: () => post({ type: 'open', key: s.key, place }) }, ic('go-to-file')))),
    s.kind !== 'boolean' ? h('div', { class: 'desc' }, prose(s.description)) : null,
    control(s, v),
    errors.has(s.key) ? h('div', { class: 'err', role: 'alert' }, errors.get(s.key)) : null,
    notes(s, v));
}

function body() {
  const visible = state.settings.filter((s) => applies(s) && matches(s));
  const nav = h('nav', { 'aria-label': 'Sections' }), main = h('div', { id: 'main' });
  for (const sec of state.sections) {
    const list = visible.filter((s) => s.section === sec.id);
    if (!list.length) continue;
    const n = list.filter(own).length;
    nav.append(h('a', { href: '#', 'data-nav': sec.id, onclick: (e) => { e.preventDefault(); document.getElementById('s-' + sec.id).scrollIntoView(); } }, sec.title, n ? h('span', { class: 'n', title: n + ' set here' }, String(n)) : null));
    const el = h('section', { id: 's-' + sec.id }, h('h2', {}, sec.title));
    if (sec.id === 'auth' && !ui.filter) el.append(h('div', { class: 'links' }, link('Set it up step by step', { type: 'auth' }), h('span', { class: 'muted' }, ', with credentials in your keychain.')));
    let group = '';
    for (const s of list) {
      if ((s.group || '') !== group) { group = s.group || ''; if (group) el.append(h('h3', { class: 'group' }, group)); }
      el.append(row(s));
    }
    main.append(el);
  }
  if (!visible.length) main.append(h('div', { class: 'empty' }, ic('search'), h('div', {}, ui.filter ? 'No setting matches "' + ui.filter + '".' : 'Nothing is set here yet.'),
    h('a', { href: '#', onclick: (e) => { e.preventDefault(); ui.filter = ''; ui.changed = false; saveUi(); draw(); } }, 'Show every setting')));
  return h('div', { class: 'cols' }, nav, main);
}

function page() {
  if (problem) {
    const button = (type, label, main) => h('button', { class: main ? 'btn primary' : 'btn', onclick: () => post({ type }) }, label);
    return [h('div', { class: 'empty' }, ic('warning'), h('div', {}, problem),
      ...(untrusted ? [h('div', {}, button('trust', 'Manage Workspace Trust', true), ' ', button('settingsFile', 'Open settings.json')) ] : [button('retry', 'Try Again', true)]))];
  }
  if (!state) return [h('div', { class: 'empty' }, ic('loading'), h('div', {}, 'Reading settings…'))];
  if (!state.places.some((p) => p.id === ui.place)) ui.place = '0:';
  const clear = () => { drafts.clear(); errors.clear(); };
  const project = h('select', { 'data-key': 'project', 'aria-label': 'Project', onchange: (e) => { clear(); post({ type: 'project', root: e.target.value }); } },
    state.projects.map((p) => h('option', { value: p.root, selected: p.root === state.root, title: p.root }, p.label)));
  const profile = h('select', { 'data-key': 'profile', 'aria-label': 'Profile in use', title: 'The profile this project\\'s runs use', onchange: (e) => post({ type: 'profile', name: e.target.value }) },
    h('option', { value: '' }, 'default'), state.profiles.map((p) => h('option', { value: p, selected: p === state.profile }, p)));
  const search = h('input', { type: 'text', class: 'search', placeholder: 'Search settings', 'aria-label': 'Search settings', 'data-key': 'filter', spellcheck: 'false', oninput: (e) => { ui.filter = e.target.value; reveal = null; saveUi(); draw(); } });
  search.value = ui.filter;
  const at = state.places[here()];
  return [
    h('div', { class: 'top' },
      h('div', { class: 'bar' }, search,
        h('label', {}, h('input', { type: 'checkbox', 'data-key': 'changed', checked: ui.changed, onchange: (e) => { ui.changed = e.target.checked; saveUi(); draw(); } }), 'Only what is set'),
        state.projects.length > 1 ? h('label', {}, 'Project', project) : null, state.profiles.length ? h('label', {}, 'Runs use', profile) : null,
        h('button', { class: 'btn', title: 'How VS Code shows Hurl: CodeLens, output, tests', onclick: () => post({ type: 'editorSettings' }) }, ic('settings-gear'), 'Editor Settings')),
      h('div', { class: 'places' }, h('div', { class: 'tabs', role: 'tablist', 'aria-label': 'Where to save' }, state.tabs.map((i) => state.places[i]).map((p) => h('button', { role: 'tab', 'data-key': 'p' + p.id, 'aria-selected': String(p === at), class: p === at ? 'on' : undefined, title: p.file,
          onclick: () => { clear(); ui.place = p.id; saveUi(); draw(); } }, p.label, state.layers[state.places.indexOf(p)].profile === state.profile && state.profile ? h('span', { class: 'badge' }, 'in use') : null))),
        h('div', { class: 'file' }, link(at.file, { type: 'open', place: at.id }, 'Open the file'))),
      h('div', { class: 'status', role: 'status' }, state.lastChange ? [h('span', {}, state.lastChange), h('a', { href: '#', 'data-key': 'undo', onclick: (e) => { e.preventDefault(); post({ type: 'undo' }); } }, 'Undo')]
        : h('span', {}, 'Changes save to this file, which your team and CI use too.'))),
    ...state.broken.map((f, i) => h('div', { class: 'banner warn' }, ic('warning'), h('div', {}, f + ' has a syntax error, so its settings are missing here and can\\'t be changed. ', link('Open it', { type: 'openBroken', index: i })))),
    body()
  ];
}

function mark() {
  const top = document.querySelector('.top');
  if (!top) return;
  const edge = top.offsetHeight + 24;
  let on = null;
  for (const s of document.querySelectorAll('section')) if (!on || s.getBoundingClientRect().top <= edge) on = s;
  for (const a of document.querySelectorAll('nav a')) a.classList.toggle('on', !!on && on.id === 's-' + a.dataset.nav);
}

function draw() {
  const active = document.activeElement;
  const keep = active && active.dataset && active.dataset.key ? { key: active.dataset.key, start: active.selectionStart, end: active.selectionEnd } : null;
  const y = window.scrollY;
  drawing = true;
  app.replaceChildren(...page());
  const top = document.querySelector('.top');
  if (top) document.documentElement.style.setProperty('--top', top.offsetHeight + 'px');
  const el = keep && [...app.querySelectorAll('[data-key]')].find((e) => e.dataset.key === keep.key);
  if (el) {
    el.focus({ preventScroll: true });
    if (el.setSelectionRange && keep.start !== null && keep.start !== undefined) try { el.setSelectionRange(keep.start, keep.end); } catch {}
  }
  window.scrollTo(0, y);
  drawing = false;
  mark();
}
function redraw() { if (down) late = true; else draw(); }
function show1(key) {
  reveal = key; ui.filter = ''; ui.changed = false;
  if (state) {
    const s = state.settings.find((x) => x.key === key || x.section === key);
    if (s && !applies(s)) ui.place = '0:';
    draw();
    const el = document.querySelector('[data-setting="' + CSS.escape(key) + '"]') || document.getElementById('s-' + key);
    if (el) el.scrollIntoView();
  }
}

window.addEventListener('pointerdown', () => { down = true; }, true);
const up = () => setTimeout(() => { down = false; if (late) { late = false; draw(); } }, 0);
window.addEventListener('pointerup', up, true);
window.addEventListener('pointercancel', up, true);
window.addEventListener('blur', up);
window.addEventListener('scroll', mark, { passive: true });
window.addEventListener('resize', mark);

window.addEventListener('message', (e) => {
  const m = e.data;
  if (m.type === 'state') {
    if (state && state.root !== m.state.root) { drafts.clear(); errors.clear(); }
    // The files changed: a refusal without a draft to correct says nothing any more.
    for (const key of [...errors.keys()]) if (!drafts.has(key)) errors.delete(key);
    state = m.state; problem = '';
  } else if (m.type === 'saved') {
    // Typed on since it was sent: keep that text.
    const d = drafts.get(m.key), sent = m.value && typeof m.value === 'object' && !Array.isArray(m.value) ? m.value.secret ?? m.value.env : Array.isArray(m.value) ? m.value : String(m.value);
    const now = d && d.text !== undefined ? Array.isArray(m.value) ? d.text.split('\\n').map((x) => x.trim()).filter(Boolean) : d.text.trim() : undefined;
    if (d && (now === undefined || same(now, typeof sent === 'string' ? sent.trim() : sent))) drafts.delete(m.key);
    errors.delete(m.key);
    state = m.state;
  } else if (m.type === 'error') {
    errors.set(m.key, m.message);
    if (drafts.has(m.key)) drafts.get(m.key).sent = undefined;
  } else if (m.type === 'problem') {
    problem = m.message; untrusted = !!m.untrusted;
  } else if (m.type === 'reveal') {
    show1(m.key);
    return;
  } else return;
  redraw();
});
if (state) draw();
`;
