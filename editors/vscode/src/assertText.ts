/** What each assert of a run checked, in words a person reads: the line of the .hurl file. */
export interface AssertRow {
    line: number;
    success: boolean;
    /** The assert as written, e.g. `jsonpath "$.name" == "Ada"`. */
    text: string;
    /** Hurl's message: on a failure, what it found instead. */
    message?: string;
}

/**
 * One result per checked line. Hurl checks a status line such as `HTTP 200` twice, the
 * version and then the status, and reports both on that line; counted apart, a request with
 * one written check reads as two passed asserts. A line's failures are all kept.
 */
export function perLine<T extends { line: number; success: boolean; test?: string }>(asserts: T[]): T[] {
    return asserts.filter((a, i) => a.test !== undefined || !asserts.some((b, j) =>
        b.test === undefined && b.line === a.line && j !== i && (a.success ? !b.success || j > i : false)));
}

/**
 * Labels Hurl's assert results with their source line. Hurl checks a status line such as
 * `HTTP 200` twice, the version and then the status, so those two get told apart.
 */
export function assertRows(asserts: { line: number; success: boolean; message?: string; test?: string }[], source: string): AssertRow[] {
    const lines = source.split(/\r?\n/);
    const seen = new Map<number, number>();
    return asserts.map((a) => {
        if (a.test !== undefined) {
            // A script hook's test(): named by the hook, at its `# @after` line.
            const hook = /@(?:before|after)\s+(\S+)/.exec(lines[a.line - 1] ?? '')?.[1];
            return { line: a.line, success: a.success, text: `test "${a.test}"${hook ? ` (${hook})` : ''}`, message: a.success ? undefined : a.message };
        }
        const raw = (lines[a.line - 1] ?? '').trim();
        const nth = seen.get(a.line) ?? 0;
        seen.set(a.line, nth + 1);
        const status = /^HTTP(\/[\d.]+)?\s+(\S+)/.exec(raw);
        let text = raw || `line ${a.line}`;
        if (status) {
            const count = asserts.filter((x) => x.line === a.line).length;
            text = count > 1 && nth === 0 ? `HTTP version (${status[1] ? `HTTP${status[1]}` : 'any'})` : `status ${status[2]}`;
        }
        return { line: a.line, success: a.success, text, message: a.success ? undefined : a.message };
    // `HTTP 200` names no version: that check always passes and isn't one the person wrote.
    }).filter((r) => !(r.success && r.text === 'HTTP version (any)'));
}
