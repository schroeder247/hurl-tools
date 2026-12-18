/**
 * The anatomy of each request in a Hurl file: which lines are headers, which section, the
 * body (and its kind) and the expected response. Pure, so it is unit-tested with mocha; the
 * editor shows it as headings, separators and folding in anatomyView.ts.
 */
import { parseEntries } from './model';

export type AreaKind = 'headers' | 'section' | 'body' | 'response';

export interface Area {
    kind: AreaKind;
    /** Heading text, e.g. "Headers", "Body · JSON", "Response". */
    label: string;
    /** First and last line (0-based, inclusive) with content. */
    start: number;
    end: number;
    /** 1-based index of the entry this area belongs to. */
    entry: number;
}

export interface EntryAnatomy {
    index: number;
    /** First line of the entry, including the comment block right above its request line. */
    top: number;
    requestLine: number;
    end: number;
    areas: Area[];
}

const SECTION = /^\[([A-Za-z]+)\]\s*(#.*)?$/;
const STATUS = /^HTTP(\/[\d.]+)?\s+(\d{3}|\*)(\s|#|$)/;
const HEADER = /^[A-Za-z0-9!#$%&'*+.^_`|~{}-]+\s*:/;
const FENCE_KINDS: Record<string, string> = { json: 'JSON', xml: 'XML', graphql: 'GraphQL', base64: 'Base64', hex: 'Hex', raw: 'Text' };

/** The kind of a body from its first line, or undefined when the line does not start a body. */
export function bodyKind(trimmed: string): string | undefined {
    if (trimmed.startsWith('```')) {
        const lang = trimmed.slice(3).trim().split(/\s/)[0];
        return FENCE_KINDS[lang] ?? 'Text';
    }
    if (trimmed.startsWith('{{')) {
        return undefined;
    }
    if (trimmed.startsWith('{') || (trimmed.startsWith('[') && !SECTION.test(trimmed))) {
        return 'JSON';
    }
    if (/^<[?!A-Za-z]/.test(trimmed)) {
        return 'XML';
    }
    if (trimmed.startsWith('`')) {
        return 'Text';
    }
    if (trimmed.startsWith('base64,')) {
        return 'Base64';
    }
    if (trimmed.startsWith('hex,')) {
        return 'Hex';
    }
    const file = /^file,([^;]*);/.exec(trimmed);
    if (file) {
        return `File · ${file[1].trim()}`;
    }
    return undefined;
}

/** Friendly names for sections, for folded text and tooltips. */
export const SECTION_NAMES: Record<string, string> = {
    Query: 'Query parameters',
    QueryStringParams: 'Query parameters',
    Form: 'Form fields',
    FormParams: 'Form fields',
    Multipart: 'Multipart form',
    MultipartFormData: 'Multipart form',
    Cookies: 'Cookies',
    BasicAuth: 'Basic auth',
    Options: 'Options',
    Captures: 'Captures',
    Asserts: 'Asserts',
};

export function anatomy(text: string): EntryAnatomy[] {
    const lines = text.split(/\r?\n/);
    const out: EntryAnatomy[] = [];
    for (const e of parseEntries(text)) {
        let top = e.line;
        while (top > 0 && lines[top - 1].trim().startsWith('#')) {
            top--;
        }
        const areas: Area[] = [];
        let current: Area | undefined;
        let inFence = false;
        let inResponse = false;
        const open = (kind: AreaKind, label: string, line: number) => {
            current = { kind, label, start: line, end: line, entry: e.index };
            areas.push(current);
        };
        for (let i = e.line + 1; i <= e.endLine; i++) {
            const trimmed = lines[i].trim();
            if (inFence) {
                if (current) {
                    current.end = i;
                }
                if (trimmed.startsWith('```')) {
                    inFence = false;
                }
                continue;
            }
            if (trimmed === '' || trimmed.startsWith('#')) {
                continue;
            }
            const section = SECTION.exec(trimmed);
            if (STATUS.test(trimmed)) {
                inResponse = true;
                open('response', 'Response', i);
            } else if (section) {
                open('section', SECTION_NAMES[section[1]] ?? section[1], i);
            } else if (!inResponse && current?.kind !== 'body' && bodyKind(trimmed)) {
                open('body', `Body · ${bodyKind(trimmed)}`, i);
                if (trimmed.startsWith('```') && !trimmed.slice(3).includes('```')) {
                    inFence = true;
                }
            } else if (!inResponse && !current && HEADER.test(trimmed)) {
                open('headers', 'Headers', i);
            } else if (current) {
                current.end = i;
                if (current.kind === 'section' && trimmed.startsWith('```') && !trimmed.slice(3).includes('```')) {
                    inFence = true;
                }
            }
        }
        out.push({ index: e.index, top, requestLine: e.line, end: e.endLine, areas });
    }
    return out;
}

/**
 * Indentation folds inside a body (JSON objects and arrays, XML elements), the same rule
 * VS Code uses when no folding provider exists: a line folds down to the last line after it
 * that is indented deeper. Registering a folding provider for Hurl turns VS Code's own
 * indentation folding off, so bodies get it back here.
 */
export function indentFolds(lines: string[], start: number, end: number): [number, number][] {
    const indent = (l: string) => l.length - l.trimStart().length;
    const out: [number, number][] = [];
    for (let i = start; i < end; i++) {
        if (lines[i].trim() === '') {
            continue;
        }
        const base = indent(lines[i]);
        let last = i;
        for (let j = i + 1; j <= end; j++) {
            if (lines[j].trim() === '') {
                continue;
            }
            if (indent(lines[j]) > base) {
                last = j;
            } else {
                // A closing bracket at the same depth belongs to the fold (`{` … `}`).
                if (/^[\]}]|^<\//.test(lines[j].trim()) && last > i) {
                    last = j;
                }
                break;
            }
        }
        if (last > i) {
            out.push([i, last]);
        }
    }
    return out;
}
