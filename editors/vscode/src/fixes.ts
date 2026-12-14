/** Pure helpers for the quick fixes in quickFixes.ts. */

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
        if (/^\[[A-Za-z]+\]$/.test(t)) {
            inCaptures = t === '[Captures]';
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
