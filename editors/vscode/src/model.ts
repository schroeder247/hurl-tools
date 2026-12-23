/**
 * Pure helpers over Hurl source text: where entries start, what they capture and which
 * variables they use. No `vscode` import, so these are unit-tested with plain mocha.
 */
import { numberText } from './json';

/** The same list as hurl-project's `requests.rs`. */
export const HTTP_METHODS = [
    'GET', 'POST', 'PUT', 'DELETE', 'PATCH', 'HEAD', 'OPTIONS', 'CONNECT', 'TRACE', 'QUERY',
    'LINK', 'UNLINK', 'PURGE', 'LOCK', 'UNLOCK', 'PROPFIND', 'VIEW'
];

/** One request/response entry in a Hurl file. Lines are 0-based. */
export interface HurlEntry {
    /** 1-based entry index, as Hurl numbers them. */
    index: number;
    /** Line of the request line (`GET https://...`). */
    line: number;
    /** Last line that belongs to this entry, trailing blank lines excluded. */
    endLine: number;
    method: string;
    url: string;
    /** Variables set by this entry's `[Captures]` section. */
    captures: string[];
    /** Variables referenced as `{{name}}` anywhere in the entry. */
    uses: string[];
    /** Line of the `HTTP ...` status line, if the entry has a response section. */
    statusLine?: number;
    /** Line of the `[Asserts]` header, if any. */
    assertsLine?: number;
    /** From a `# @name <name>` comment directly above the request line. */
    name?: string;
}

const METHOD_LINE = /^\s*([A-Z]+)\s+(\S.*?)\s*$/;
const STATUS_LINE = /^\s*HTTP(\/[\d.]+)?\s+(\d{3}|\*)\s*(#.*)?$/;
const SECTION = /^\s*\[([A-Za-z]+)\]\s*(#.*)?$/;
const CAPTURE = /^\s*([A-Za-z_][A-Za-z0-9_-]*)\s*:/;
const VARIABLE = /\{\{\s*([\p{L}\p{N}_-]+)\s*\}\}/gu;

/** The request line `text` is, as `[all, method, target]`: the rule of hurl-project's `requests.rs`. */
export function isMethodLine(text: string): RegExpMatchArray | null {
    const m = METHOD_LINE.exec(text);
    if (!m || m[1] === 'HTTP') {
        return null;
    }
    // Any uppercase word followed by a URL-ish token is a request line in Hurl, but we
    // require a known method or a URL/template target to avoid false positives in bodies.
    const target = m[2];
    if (HTTP_METHODS.includes(m[1]) || /^(https?:\/\/|\{\{|\/)/.test(target)) {
        return m;
    }
    return null;
}

const NAME_COMMENT = /^\s*#\s*@name\s+(\S+)/;

/** The `# @name` in the run of comment lines right above `line`, if any. */
function nameAbove(lines: string[], line: number): string | undefined {
    for (let j = line - 1; j >= 0 && lines[j].trim().startsWith('#'); j--) {
        const m = NAME_COMMENT.exec(lines[j]);
        if (m) {
            return m[1];
        }
    }
    return undefined;
}

/** Whether a line opens a multiline string, or closes the one it is in: ```json { } ``` does neither. */
function togglesFence(line: string): boolean {
    return line.split('```').length % 2 === 0;
}

/** Splits Hurl source into entries. Multiline strings (```) and comments are skipped. */
export function parseEntries(text: string): HurlEntry[] {
    const lines = text.split(/\r?\n/);
    const entries: HurlEntry[] = [];
    let inMultiline = false;
    let section = '';
    let current: HurlEntry | undefined;

    const close = (upTo: number) => {
        if (!current) {
            return;
        }
        let end = upTo;
        while (end > current.line && lines[end].trim() === '') {
            end--;
        }
        current.endLine = end;
    };

    for (let i = 0; i < lines.length; i++) {
        const raw = lines[i];
        const trimmed = raw.trim();

        if (!inMultiline && (trimmed.startsWith('#') || trimmed === '')) {
            continue;
        }
        // A body starts with its fence; an assert has one after its predicate (body == ```).
        const inside = inMultiline;
        inMultiline = togglesFence(raw) ? !inMultiline : inMultiline;
        if (inside || trimmed.startsWith('```')) {
            collectUses(raw, current);
            continue;
        }

        const m = isMethodLine(raw);
        if (m) {
            close(i - 1);
            current = {
                index: entries.length + 1,
                line: i,
                endLine: i,
                method: m[1],
                url: m[2].replace(/\s+#.*$/, ''),
                captures: [],
                uses: []
            };
            const name = nameAbove(lines, i);
            if (name) {
                current.name = name;
            }
            entries.push(current);
            section = '';
            collectUses(raw, current);
            continue;
        }
        if (!current) {
            continue;
        }

        if (STATUS_LINE.test(raw)) {
            current.statusLine = i;
            section = '';
        } else {
            const s = SECTION.exec(raw);
            if (s) {
                section = s[1];
                if (section === 'Asserts') {
                    current.assertsLine = i;
                }
            } else if (section === 'Captures' && current.statusLine !== undefined) {
                const c = CAPTURE.exec(raw);
                if (c && !current.captures.includes(c[1])) {
                    current.captures.push(c[1]);
                }
            }
        }
        collectUses(raw, current);
    }
    close(lines.length - 1);
    return entries;
}

function collectUses(raw: string, entry: HurlEntry | undefined): void {
    if (!entry) {
        return;
    }
    VARIABLE.lastIndex = 0;
    let m: RegExpExecArray | null;
    while ((m = VARIABLE.exec(raw)) !== null) {
        if (!entry.uses.includes(m[1])) {
            entry.uses.push(m[1]);
        }
    }
}

/**
 * Returns the entry that contains `line` (0-based), or the closest one above it. With the
 * file's `text`, a line in the comment block right above a request (`# @name`, `# @before`,
 * a description) belongs to that request, as its CodeLens shows.
 */
export function entryAtLine(entries: HurlEntry[], line: number, text?: string): HurlEntry | undefined {
    if (text !== undefined) {
        const next = entries.find((e) => e.line > line);
        if (next) {
            const lines = text.split(/\r?\n/);
            let i = line;
            while (i < next.line && lines[i]?.trim().startsWith('#')) {
                i++;
            }
            if (i === next.line) {
                return next;
            }
        }
    }
    let found: HurlEntry | undefined;
    for (const e of entries) {
        if (e.line <= line) {
            found = e;
        } else {
            break;
        }
    }
    return found;
}

/** A short label such as `GET /users/{{id}}` for trees and graphs. */
export function entryLabel(entry: HurlEntry): string {
    const url = entry.url.replace(/^\{\{\s*[A-Za-z_][\w-]*\s*\}\}/, '').replace(/^https?:\/\/[^/]+/, '');
    return `${entry.method} ${url || '/'}`;
}

/** Data flow between entries: who captures a variable, who uses it, and external inputs. */
export interface Pipeline {
    nodes: { index: number; label: string; line: number; captures: string[] }[];
    /** Variables used but never captured earlier in the file: .env, profiles, secrets. */
    inputs: { name: string; usedBy: number[] }[];
    /** `from` captured `variable` and `to` uses it. */
    edges: { from: number; to: number; variable: string }[];
}

export function buildPipeline(entries: HurlEntry[]): Pipeline {
    const capturedBy = new Map<string, number>();
    const inputs = new Map<string, number[]>();
    const edges: Pipeline['edges'] = [];

    for (const e of entries) {
        for (const v of e.uses) {
            const from = capturedBy.get(v);
            if (from !== undefined && from !== e.index) {
                edges.push({ from, to: e.index, variable: v });
            } else if (from === undefined) {
                const users = inputs.get(v) ?? [];
                users.push(e.index);
                inputs.set(v, users);
            }
        }
        for (const c of e.captures) {
            capturedBy.set(c, e.index);
        }
    }

    return {
        nodes: entries.map((e) => ({ index: e.index, label: entryLabel(e), line: e.line, captures: e.captures })),
        inputs: [...inputs.entries()].map(([name, usedBy]) => ({ name, usedBy })),
        edges
    };
}

/** Renders a pipeline as a Mermaid flowchart, for READMEs and pull requests. */
export function pipelineToMermaid(p: Pipeline): string {
    const out = ['flowchart TD'];
    const q = (s: string) => s.replace(/"/g, '#quot;').replace(/</g, '#lt;').replace(/>/g, '#gt;');
    for (const i of p.inputs) {
        out.push(`    in_${i.name}(["${q(i.name)}"])`);
    }
    for (const n of p.nodes) {
        out.push(`    e${n.index}["${n.index}. ${q(n.label)}"]`);
    }
    for (let k = 1; k < p.nodes.length; k++) {
        out.push(`    e${p.nodes[k - 1].index} -.-> e${p.nodes[k].index}`);
    }
    for (const e of p.edges) {
        out.push(`    e${e.from} -- ${e.variable} --> e${e.to}`);
    }
    for (const i of p.inputs) {
        for (const u of i.usedBy) {
            out.push(`    in_${i.name} --> e${u}`);
        }
    }
    return out.join('\n') + '\n';
}

/** Builds a JSONPath such as `$.users[0]['first-name']` from object keys and array indexes. */
export function jsonPathOf(path: (string | number)[]): string {
    let out = '$';
    for (const p of path) {
        if (typeof p === 'number') {
            out += `[${p}]`;
        } else if (/^[A-Za-z_][A-Za-z0-9_]*$/.test(p)) {
            out += `.${p}`;
        } else {
            out += `['${p.replace(/\\/g, '\\\\').replace(/'/g, "\\'")}']`;
        }
    }
    return out;
}

/** Text as a quoted Hurl string, which reads back as that text: `{{` in it is no template. */
export function hurlString(text: string): string {
    return JSON.stringify(text)
        .replace(/\\(u([0-9a-f]{4})|.)/g, (m, _c, hex?: string) => {
            // JSON.stringify writes half of a surrogate pair as \ud83d, which is no character.
            return hex ? `\\u{${/^d[89a-f]/.test(hex) ? 'fffd' : hex.replace(/^0+(?=.)/, '')}}` : m;
        })
        .replace(/\{(?=\{)/g, '\\u{7b}');
}

/** A number's text without an exponent, which Hurl doesn't read: `1e-7` as `0.0000001`. */
function plainNumber(text: string): string | undefined {
    const m = /^(-?)(\d+)(?:\.(\d+))?[eE]([+-]?\d+)$/.exec(text);
    if (!m) {
        return /^-?\d+(\.\d+)?$/.test(text) ? text : undefined;
    }
    const [, sign, int, frac = '', exp] = m;
    const point = int.length + Number(exp);
    if (Math.abs(point) > 60) {
        return undefined;
    }
    const digits = (int + frac).padStart(int.length + frac.length + Math.max(1 - point, 0), '0');
    const at = Math.max(point, 1);
    const whole = digits.slice(0, at).padEnd(at, '0').replace(/^0+(?=\d)/, '');
    const rest = digits.slice(at).replace(/0+$/, '');
    return sign + whole + (rest ? `.${rest}` : '');
}

/** A JSON value as a Hurl predicate value; undefined for a number that Hurl has no way to write. */
export function hurlLiteral(value: unknown): string | undefined {
    const number = numberText(value);
    if (number !== undefined) {
        const plain = plainNumber(number);
        // Hurl loses the sign of an integer below the smallest it holds.
        return plain && /^-\d{19,}$/.test(plain) && BigInt(plain) < -(2n ** 63n) ? undefined : plain;
    }
    if (value === null || typeof value === 'boolean') {
        return String(value);
    }
    return hurlString(typeof value === 'string' ? value : JSON.stringify(value) ?? '');
}

/** A line that starts a response's body, where a header, a section or an assert could be. */
const BODY_START = /^\s*(\{(?!\{[^}]*\}\}.*:)|[<`"]|\[(?![A-Za-z]+\]\s*(#.*)?$)|(file|hex|base64),|(true|false|null|-?\d[\d.eE+-]*)\s*$)/;

/**
 * Computes the edit that adds `line` to an entry's `[Asserts]` (or `[Captures]`)
 * section, creating the section, and the `HTTP` status line if needed.
 * Returns the 0-based line to insert before and the text to insert.
 */
export function sectionInsertion(
    text: string,
    entry: HurlEntry,
    section: 'Asserts' | 'Captures',
    line: string,
    status: number | undefined
): { atLine: number; text: string } {
    const lines = text.split(/\r?\n/);
    // The comments above the next request (`# @name`, hooks) are its own: insert before them.
    let end = entry.endLine;
    while (end > (entry.statusLine ?? entry.line) && /^\s*(#|$)/.test(lines[end])) {
        end--;
    }
    if (entry.statusLine === undefined) {
        return { atLine: end + 1, text: `HTTP ${status ?? '*'}\n[${section}]\n${line}\n` };
    }
    // The body, when the response is compared with one, comes last: sections go before it.
    let fence = false;
    for (let i = entry.statusLine + 1; i <= end; i++) {
        if (!fence && BODY_START.test(lines[i])) {
            end = i - 1;
            break;
        }
        fence = togglesFence(lines[i]) ? !fence : fence;
    }
    // Find the section within the entry's response part.
    let header = -1;
    for (let i = entry.statusLine + 1; i <= end; i++) {
        const s = SECTION.exec(lines[i]);
        if (s && s[1] === section) {
            header = i;
        }
    }
    if (header === -1) {
        return { atLine: end + 1, text: `[${section}]\n${line}\n` };
    }
    // Append after the section's last non-blank line.
    let last = header;
    for (let i = header + 1; i <= end; i++) {
        if (SECTION.exec(lines[i])) {
            break;
        }
        if (lines[i].trim() !== '') {
            last = i;
        }
    }
    return { atLine: last + 1, text: `${line}\n` };
}

/**
 * Splits Hurl source into notebook cells, one per entry, with the comment block right
 * above an entry kept in its cell. Joining the cells with newlines gives the file back
 * byte for byte, so a .hurl file opened as a notebook stays a plain .hurl file.
 */
export function splitCells(text: string): { cells: string[]; trailingNewline: boolean; eol: '\n' | '\r\n' } {
    // Cells hold LF lines; the file's own line ending comes back on join (Windows checkouts
    // are often CRLF, and a stray \r would shift every line number after the first cell).
    const eol = text.includes('\r\n') ? '\r\n' : '\n';
    const lf = text.replace(/\r\n/g, '\n');
    const trailingNewline = lf.endsWith('\n');
    const lines = (trailingNewline ? lf.slice(0, -1) : lf).split('\n');
    const starts = parseEntries(lf).map((e) => {
        let s = e.line;
        while (s > 0 && lines[s - 1].trim().startsWith('#')) {
            s--;
        }
        return s;
    });
    const bounds = [0, ...starts.filter((s) => s > 0), lines.length];
    const cells: string[] = [];
    for (let i = 0; i + 1 < bounds.length; i++) {
        if (bounds[i + 1] > bounds[i]) {
            cells.push(lines.slice(bounds[i], bounds[i + 1]).join('\n'));
        }
    }
    return { cells: cells.length ? cells : [''], trailingNewline, eol };
}

/** Markdown as the comment lines it is in a .hurl file, one per line, so line numbers match. */
export function commentLines(markdown: string): string {
    return markdown.split(/\r?\n/).map((l) => `# ${l}`.trimEnd()).join('\n');
}

export function joinCells(cells: string[], trailingNewline: boolean, eol: '\n' | '\r\n' = '\n'): string {
    const text = cells.map((c) => c.replace(/\r\n/g, '\n')).join('\n') + (trailingNewline ? '\n' : '');
    return eol === '\n' ? text : text.replace(/\n/g, eol);
}
