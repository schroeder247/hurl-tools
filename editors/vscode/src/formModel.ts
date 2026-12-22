/**
 * The request form's model: an entry's headers, `[Query]`, `[Form]` and `[Multipart]`
 * rows read from the .hurl text, and the one-range text edits that the form's changes
 * make. The .hurl file stays the source of truth: the form only reads it and edits it,
 * one line at a time, so comments, other sections and formatting are kept.
 * No `vscode` import, so these are unit-tested with plain mocha.
 */
import { HTTP_METHODS, parseEntries } from './model';

export type FormKind = 'headers' | 'query' | 'form' | 'multipart';
export const FORM_KINDS: FormKind[] = ['headers', 'query', 'form', 'multipart'];

/** Section names Hurl accepts for each kind; the first is what new sections are called. */
const SECTION_NAMES: Record<Exclude<FormKind, 'headers'>, string[]> = {
    query: ['Query', 'QueryStringParams'],
    form: ['Form', 'FormParams'],
    multipart: ['Multipart', 'MultipartFormData']
};
const REQUEST_SECTIONS = ['Options', 'Query', 'QueryStringParams', 'Form', 'FormParams', 'Multipart', 'MultipartFormData', 'Cookies', 'BasicAuth'];

export interface FormField {
    name: string;
    /** The value, unescaped. For a multipart file: its path. */
    value: string;
    /** A multipart file upload (`name: file,path; type`). */
    file?: boolean;
    contentType?: string;
    /** 0-based line in the file. */
    line: number;
}

export interface FormSection {
    kind: FormKind;
    /** The section header as written (`FormParams`), absent for headers. */
    name?: string;
    /** 0-based line of the `[Section]` header. */
    headerLine?: number;
    fields: FormField[];
}

export interface RequestForm {
    /** 0-based request line. */
    line: number;
    method: string;
    url: string;
    sections: Partial<Record<FormKind, FormSection>>;
    /** The entry's request body that the form doesn't edit (JSON, XML, text, file…). */
    otherBody?: string;
    /** 0-based line of the `HTTP` status line, or the line after the entry. */
    requestEnd: number;
}

const SECTION = /^\s*\[([A-Za-z]+)\]\s*(#.*)?$/;
const STATUS_LINE = /^\s*HTTP(\/[\d.]+)?\s+(\d{3}|\*)\s*(#.*)?$/;
/** A request header: a token, then `:`. Templates may stand in for the name. */
const HEADER = /^\s*(\{\{[^}]*\}\}|\\u\{[0-9A-Fa-f]+\}|\\.|[\p{L}\p{N}!#$%&'*+.^_`|~{}@[\]-])+\s*:/u;

/** Splits `key: value # comment` into its parts, honouring Hurl's `\` escapes. */
export function splitKeyValue(raw: string): { key: string; value: string; comment: string } | undefined {
    let i = 0;
    let key = '';
    const s = raw.replace(/^\s+/, '');
    for (; i < s.length; i++) {
        const c = s[i];
        if (c === '\\' && i + 1 < s.length) {
            key += c + s[i + 1];
            i++;
            continue;
        }
        if (c === ':') {
            break;
        }
        key += c;
    }
    if (i >= s.length) {
        return undefined;
    }
    let value = '';
    let j = i + 1;
    for (; j < s.length; j++) {
        const c = s[j];
        if (c === '\\' && j + 1 < s.length) {
            value += c + s[j + 1];
            j++;
            continue;
        }
        if (c === '#') {
            break;
        }
        value += c;
    }
    return { key: key.trim(), value: value.trim(), comment: s.slice(j).trim() };
}

const ESCAPES: Record<string, string> = { n: '\n', t: '\t', r: '\r', b: '\b', f: '\f' };

/** Hurl's `\` escapes to text: `\#` → `#`, `\n` → newline, `\u{41}` → `A`. */
export function unescapeHurl(s: string): string {
    return s.replace(/\\(u\{([0-9A-Fa-f]+)\}|.)/g, (m, c: string, hex?: string) => {
        if (hex) {
            const code = parseInt(hex, 16);
            return code <= 0x10ffff ? String.fromCodePoint(code) : m;
        }
        return ESCAPES[c] ?? c;
    });
}

/** Text to a Hurl value: escapes what would end or change it. Templates stay as written. */
export function escapeValue(s: string): string {
    return s.replace(/\\/g, '\\\\').replace(/#/g, '\\#').replace(/\n/g, '\\n').replace(/\r/g, '\\r').replace(/\t/g, '\\t').trim()
        // eslint-disable-next-line no-control-regex
        .replace(/[\x00-\x1f\x7f]/g, unicodeEscape);
}

function unicodeEscape(c: string): string {
    return `\\u{${c.codePointAt(0)!.toString(16)}}`;
}

/**
 * Text to a Hurl key: what Hurl doesn't take in one is escaped (a space as `\u{20}`), and so
 * is a `[` at its start, which would open a section or a body. Templates stay as written.
 */
export function escapeKey(s: string): string {
    return s.trim().replace(/\{\{[^{}]*\}\}|[^\p{L}\p{N}_.\-[\]@$]|^\[/gu, (c) => {
        if (c.length > 2) {
            return c;
        }
        return c === ':' || c === '#' || c === '\\' ? `\\${c}` : unicodeEscape(c);
    });
}

/** A key Hurl reads as written, with no escapes: letters, digits, `_-.[]@$` and templates. */
export function isPlainKey(s: string): boolean {
    return /^([A-Za-z0-9_.\-[\]@$]|\{\{[^}]*\}\})+$/.test(s);
}

function fieldLine(kind: FormKind, f: { name: string; value: string; file?: boolean; contentType?: string }): string {
    const key = escapeKey(f.name);
    if (kind === 'multipart' && f.file) {
        const path = f.value.trim().replace(/\\/g, '\\\\').replace(/;/g, '\\;').replace(/#/g, '\\#').replace(/ /g, '\\ ');
        return `${key}: file,${path};${f.contentType?.trim() ? ` ${f.contentType.trim()}` : ''}`;
    }
    const v = escapeValue(f.value);
    return v ? `${key}: ${v}` : `${key}:`;
}

function parseField(kind: FormKind, raw: string, line: number): FormField | undefined {
    const kv = splitKeyValue(raw);
    if (!kv || kv.key === '') {
        return undefined;
    }
    if (kind === 'multipart') {
        const m = /^file,((?:\\.|[^;])*);\s*(.*)$/.exec(kv.value);
        if (m) {
            return { name: unescapeHurl(kv.key), value: unescapeHurl(m[1].trim()), file: true, contentType: m[2].trim() || undefined, line };
        }
    }
    return { name: unescapeHurl(kv.key), value: unescapeHurl(kv.value), line };
}

function kindOf(section: string): FormKind | undefined {
    for (const [k, names] of Object.entries(SECTION_NAMES)) {
        if (names.includes(section)) {
            return k as FormKind;
        }
    }
    return undefined;
}

/** Reads the form of the entry at `entryLine` (0-based request line, or any line in it). */
export function parseRequestForm(text: string, entryLine: number): RequestForm | undefined {
    const lines = text.split(/\r?\n/);
    const entries = parseEntries(text);
    let entry = entries[0];
    for (const e of entries) {
        if (e.line <= entryLine) {
            entry = e;
        }
    }
    if (!entry) {
        return undefined;
    }
    const next = entries.find((e) => e.line > entry.line);
    const last = next ? next.line - 1 : lines.length - 1;
    const form: RequestForm = { line: entry.line, method: entry.method, url: entry.url, sections: {}, requestEnd: last + 1 };
    const headers: FormSection = { kind: 'headers', fields: [] };
    form.sections.headers = headers;
    let current: FormSection | undefined = headers;
    let inHeaders = true;
    let fence = false;
    for (let i = entry.line + 1; i <= last; i++) {
        const raw = lines[i];
        const t = raw.trim();
        if (fence) {
            if (t.startsWith('```')) {
                fence = false;
            }
            continue;
        }
        if (STATUS_LINE.test(raw)) {
            form.requestEnd = i;
            break;
        }
        if (t === '' || t.startsWith('#')) {
            continue;
        }
        const s = SECTION.exec(raw);
        if (s && REQUEST_SECTIONS.includes(s[1])) {
            inHeaders = false;
            const kind = kindOf(s[1]);
            current = kind ? { kind, name: s[1], headerLine: i, fields: [] } : undefined;
            if (kind && current) {
                form.sections[kind] = current;
            }
            continue;
        }
        if (inHeaders && HEADER.test(raw) && current === headers) {
            const f = parseField('headers', raw, i);
            if (f) {
                headers.fields.push(f);
            }
            continue;
        }
        if (current && current !== headers && /:/.test(t) && !/^([["<`]|\{(?!\{))/.test(t)) {
            const f = parseField(current.kind, raw, i);
            if (f) {
                current.fields.push(f);
                continue;
            }
        }
        // Anything else is the body: it ends the request sections.
        inHeaders = false;
        current = undefined;
        if (form.otherBody === undefined) {
            form.otherBody = bodyLabel(t);
        }
        if (t.startsWith('```') && !t.slice(3).includes('```')) {
            fence = true;
        }
    }
    return form;
}

function bodyLabel(t: string): string {
    if (t.startsWith('{') || t.startsWith('[')) {
        return 'JSON';
    }
    if (t.startsWith('<')) {
        return 'XML';
    }
    if (t.startsWith('```')) {
        const lang = t.slice(3).trim().split(/\s/)[0];
        return lang ? `${lang} text` : 'text';
    }
    if (t.startsWith('file,')) {
        return 'file';
    }
    if (t.startsWith('base64,') || t.startsWith('hex,')) {
        return 'bytes';
    }
    return 'text';
}

/** One change the form asks for. `index` counts the section's fields from 0. */
export type FormOp =
    | { op: 'set'; kind: FormKind; index: number; name: string; value: string; file?: boolean; contentType?: string }
    | { op: 'add'; kind: FormKind; name: string; value: string; file?: boolean; contentType?: string }
    | { op: 'remove'; kind: FormKind; index: number }
    /** Turns `[Form]` into `[Multipart]` or back; file rows can't go to `[Form]`. */
    | { op: 'convert'; from: 'form' | 'multipart'; to: 'form' | 'multipart' };

/** Replace lines `start`..`end` (0-based, end exclusive) with `lines`. */
export interface LineEdit {
    start: number;
    end: number;
    lines: string[];
}

/**
 * Where a new request section goes: after the last row of the last request section (comments
 * inside it stay with it), else after the headers, so it lands before the body and response.
 */
function newSectionLine(lines: string[], form: RequestForm): number {
    let after = form.line;
    for (const f of form.sections.headers?.fields ?? []) {
        after = Math.max(after, f.line);
    }
    let inSection = false;
    for (let i = form.line + 1; i < form.requestEnd; i++) {
        const t = lines[i].trim();
        const s = SECTION.exec(lines[i]);
        if (s) {
            if (!REQUEST_SECTIONS.includes(s[1])) {
                break;
            }
            inSection = true;
            after = i;
            continue;
        }
        if (!inSection || t === '' || t.startsWith('#')) {
            continue;
        }
        if (/^([["<`]|\{(?!\{))/.test(t) || !t.includes(':')) {
            break;
        }
        after = i;
    }
    return after + 1;
}

/** The text edit for `op` on the entry at `entryLine`, or undefined when there's nothing to do. */
export function formEdit(text: string, entryLine: number, op: FormOp): LineEdit | undefined {
    const lines = text.split(/\r?\n/);
    const form = parseRequestForm(text, entryLine);
    if (!form) {
        return undefined;
    }
    if (op.op === 'convert') {
        const sec = form.sections[op.from];
        if (!sec || sec.headerLine === undefined || op.from === op.to || form.sections[op.to]) {
            return undefined;
        }
        if (op.to === 'form' && sec.fields.some((f) => f.file)) {
            return undefined;
        }
        const to = SECTION_NAMES[op.to][sec.name === SECTION_NAMES[op.from][1] ? 1 : 0];
        return { start: sec.headerLine, end: sec.headerLine + 1, lines: [lines[sec.headerLine].replace(/\[[A-Za-z]+\]/, `[${to}]`)] };
    }
    const sec = form.sections[op.kind];
    // A row without a name is no Hurl.
    if (op.op !== 'remove' && op.name.trim() === '') {
        return undefined;
    }
    if (op.op === 'set') {
        const f = sec?.fields[op.index];
        if (!f) {
            return undefined;
        }
        const indent = /^\s*/.exec(lines[f.line])?.[0] ?? '';
        const comment = splitKeyValue(lines[f.line])?.comment;
        const next = indent + fieldLine(op.kind, op) + (comment ? ` ${comment}` : '');
        return next === lines[f.line] ? undefined : { start: f.line, end: f.line + 1, lines: [next] };
    }
    if (op.op === 'remove') {
        const f = sec?.fields[op.index];
        if (!sec || !f) {
            return undefined;
        }
        // The last row of a section takes its header with it.
        if (sec.headerLine !== undefined && sec.fields.length === 1) {
            const start = Math.min(sec.headerLine, f.line);
            const end = Math.max(sec.headerLine, f.line) + 1;
            return { start, end, lines: lines.slice(start, end).filter((l, i) => start + i !== sec.headerLine && start + i !== f.line) };
        }
        return { start: f.line, end: f.line + 1, lines: [] };
    }
    // add
    const line = fieldLine(op.kind, op);
    if (sec && sec.fields.length > 0) {
        const at = sec.fields[sec.fields.length - 1].line + 1;
        return { start: at, end: at, lines: [line] };
    }
    if (op.kind === 'headers') {
        return { start: form.line + 1, end: form.line + 1, lines: [line] };
    }
    if (sec && sec.headerLine !== undefined) {
        return { start: sec.headerLine + 1, end: sec.headerLine + 1, lines: [line] };
    }
    const at = newSectionLine(lines, form);
    return { start: at, end: at, lines: [`[${SECTION_NAMES[op.kind][0]}]`, line] };
}

/** Applies a `LineEdit` to text (for tests and previews). */
export function applyLineEdit(text: string, e: LineEdit): string {
    const eol = text.includes('\r\n') ? '\r\n' : '\n';
    const lines = text.split(/\r?\n/);
    lines.splice(e.start, e.end - e.start, ...e.lines);
    return lines.join(eol);
}

export function isRequestLine(text: string): boolean {
    const m = /^\s*([A-Z]+)\s+\S/.exec(text);
    return !!m && HTTP_METHODS.includes(m[1]);
}
