/** Pure helpers for the quick fixes in quickFixes.ts. */
import { escapeKey, escapeValue } from './formModel';

/** Edit distance between two strings: insertions, deletions, substitutions and swaps of neighbours. */
export function distance(a: string, b: string): number {
    const d = Array.from({ length: a.length + 1 }, (_, i) => Array.from({ length: b.length + 1 }, (_, j) => (i === 0 ? j : j === 0 ? i : 0)));
    for (let i = 1; i <= a.length; i++) {
        for (let j = 1; j <= b.length; j++) {
            const cost = a[i - 1] === b[j - 1] ? 0 : 1;
            d[i][j] = Math.min(d[i - 1][j] + 1, d[i][j - 1] + 1, d[i - 1][j - 1] + cost);
            if (i > 1 && j > 1 && a[i - 1] === b[j - 2] && a[i - 2] === b[j - 1]) {
                d[i][j] = Math.min(d[i][j], d[i - 2][j - 2] + 1);
            }
        }
    }
    return d[a.length][b.length];
}

/** The candidates closest to `name`, nearest first: a likely typo, not any word. */
export function closest(name: string, candidates: Iterable<string>, max = 2): string[] {
    const limit = Math.min(max, Math.max(1, Math.floor(name.length / 3)));
    return [...new Set(candidates)]
        .filter((c) => c !== name)
        .map((c) => ({ c, d: distance(name.toLowerCase(), c.toLowerCase()) }))
        .filter((x) => x.d <= limit)
        .sort((a, b) => a.d - b.d || a.c.localeCompare(b.c))
        .map((x) => x.c);
}

/** Hurl's assert predicates (https://hurl.dev/docs/asserting-response.html#predicates). */
export const PREDICATES = [
    'contains', 'endsWith', 'exists', 'includes', 'isBoolean', 'isCollection', 'isDate', 'isEmpty', 'isFloat',
    'isInteger', 'isIpv4', 'isIpv6', 'isIsoDate', 'isList', 'isNumber', 'isObject', 'isString', 'isUuid',
    'matches', 'startsWith'
];

/** A misspelled predicate on an assert line, with where it is and what it should be. */
export function predicateTypo(line: string): { start: number; word: string; fix: string } | undefined {
    // Skip the query and its quoted argument: the predicate follows them.
    const m = /^(\s*(?:not\s+)?[a-zA-Z]+(?:\s+"(?:[^"\\]|\\.)*")?\s+(?:not\s+)?)([A-Za-z]+)\b/.exec(line);
    if (!m || PREDICATES.includes(m[2])) {
        return undefined;
    }
    const fix = closest(m[2], PREDICATES)[0];
    return fix ? { start: m[1].length, word: m[2], fix } : undefined;
}

/** Names captured in a .hurl file's [Captures] sections. */
export function capturedNames(text: string): string[] {
    const names: string[] = [];
    let inCaptures = false;
    for (const line of text.split(/\r?\n/)) {
        const t = line.trim();
        if (SECTION.test(t)) {
            inCaptures = t.startsWith('[Captures]');
        } else if (/^[A-Z]+ \S/.test(t) || /^HTTP/.test(t)) {
            inCaptures = false;
        } else if (inCaptures) {
            const m = /^([A-Za-z_][\w-]*)\s*:/.exec(t);
            if (m) {
                names.push(m[1]);
            }
        }
    }
    return names;
}

const METHOD_LINE = /^(\s*[A-Z]+\s+)(\S+)(.*)$/;
const SECTION = /^\s*\[[A-Za-z]+\]\s*(#.*)?$/;
const HEADER = /^\s*[^\s:#[{"]+\s*:/;

/** One line edit of a request: replace `line` with `text`, or insert `text` before `line` (`insert`). */
export interface LineEdit { line: number; text: string; insert?: boolean }

/** A query value as [Query] takes it: decoded (`+` is a space), then escaped for Hurl. */
function queryValue(s: string): string {
    const parts = s.split(/(\{\{[^}]*\}\})/).map((part, i) => {
        if (i % 2) {
            return part;
        }
        let text = part.replace(/\+/g, ' ');
        try {
            text = decodeURIComponent(text);
        } catch {
            // Not percent-encoded text: as it is.
        }
        // Spaces at the ends stay: escapeValue trims them, as a form does.
        const [, start, middle, end] = /^( *)([^]*?)( *)$/.exec(text)!;
        const spaces = (n: string) => '\\u{20}'.repeat(n.length);
        return spaces(start) + escapeValue(middle).replace(/\{(?=\{)/g, '\\u{7b}') + spaces(end);
    });
    return parts.join('');
}

/**
 * Moves a request line's inline query string (`GET {{host}}/pets?b={{user}}&limit=10`) to its
 * [Query] section, which encodes the values: into the section the request already has, or a new
 * one after the request's headers. Percent-encoded values are decoded, since [Query] encodes them
 * again; it sends names as they are.
 * `lines` is the whole file and `at` the request line; undefined when the URL has no query.
 */
export function moveQueryToSection(lines: string[], at: number): LineEdit[] | undefined {
    const m = isRequest(lines[at] ?? '') ? METHOD_LINE.exec(lines[at]) : null;
    if (!m) {
        return undefined;
    }
    const url = m[2];
    const q = url.indexOf('?');
    if (q < 0) {
        return undefined;
    }
    const hash = url.indexOf('#', q);
    const query = url.slice(q + 1, hash < 0 ? undefined : hash);
    const params = query
        .split('&')
        .filter((p) => p !== '')
        .map((p) => {
            const eq = p.indexOf('=');
            return eq < 0 ? `${escapeKey(p)}: ` : `${escapeKey(p.slice(0, eq))}: ${queryValue(p.slice(eq + 1))}`;
        });
    const edits: LineEdit[] = [{ line: at, text: m[1] + url.slice(0, q) + (hash < 0 ? '' : url.slice(hash)) + m[3] }];
    if (params.length === 0) {
        return edits;
    }
    // The request part ends at the response line or the next request.
    let end = at + 1;
    while (end < lines.length && !/^\s*HTTP(\/[\d.]+)?\s/.test(lines[end]) && !isRequest(lines[end])) {
        end++;
    }
    let headersEnd = at + 1;
    while (headersEnd < end && HEADER.test(lines[headersEnd]) && !SECTION.test(lines[headersEnd])) {
        headersEnd++;
    }
    const existing = lines.slice(at + 1, end).findIndex((l) => /^\s*\[(Query|QueryStringParams)\]\s*(#.*)?$/.test(l));
    if (existing >= 0) {
        let after = at + 1 + existing + 1;
        while (after < end && HEADER.test(lines[after]) && !SECTION.test(lines[after])) {
            after++;
        }
        edits.push({ line: after, text: params.join('\n'), insert: true });
    } else {
        edits.push({ line: headersEnd, text: ['[Query]', ...params].join('\n'), insert: true });
    }
    return edits;
}

const METHODS = new Set(['GET', 'POST', 'PUT', 'DELETE', 'PATCH', 'HEAD', 'OPTIONS', 'CONNECT', 'TRACE', 'QUERY']);

function isRequest(line: string): boolean {
    const w = /^\s*([A-Z]+)\s+\S/.exec(line);
    return !!w && METHODS.has(w[1]);
}
