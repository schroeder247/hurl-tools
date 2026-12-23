/** Run results without VS Code: what cached and recorded results mean. Unit tested. */
import * as path from 'path';
import { parseEntries } from './model';
import type { HurlEntryResult, RunResult } from './run';

/** A request that failed: not sent (and not skipped by a hook), or with a failed assert. */
export function entryFailed(e: { calls: unknown[]; asserts: { success: boolean }[]; skipped?: string }): boolean {
    return !e.skipped && (e.calls.length === 0 || e.asserts.some((a) => !a.success));
}

/**
 * A file's results with each request once. Hurl reports every try of a request with
 * `retry` in its [Options] (a poll) as a result of its own; as with an onError handler's
 * retries, the last one is the request's result and counts the others.
 *
 * A failed result followed by another of the same request is a try, except where
 * `repeat` sends it again after a failure (`text` is the file's, to tell the two apart).
 */
export function settleRetries<E extends { index: number; line: number; calls: unknown[]; asserts: { success: boolean }[]; skipped?: string; retries?: number }>(entries: E[], text?: string): E[] {
    const repeats = new Map<number, boolean>();
    const repeated = (line1: number) => {
        let r = repeats.get(line1);
        if (r === undefined) {
            const options = (text !== undefined && requestText(text, line1)) || '';
            r = /^\s*repeat\s*:/m.test(options) && !/^\s*retry\s*:/m.test(options);
            repeats.set(line1, r);
        }
        return r;
    };
    const out: E[] = [];
    let tries = 0;
    entries.forEach((e, i) => {
        if (entryFailed(e) && entries[i + 1]?.index === e.index && !repeated(e.line)) {
            tries++;
            return;
        }
        out.push(tries ? { ...e, retries: (e.retries ?? 0) + tries } : e);
        tries = 0;
    });
    return out;
}

/** One request's last result in `.hurl/cache/<file>.json`, as hurl-tools writes it. */
export interface CacheEntry {
    index: number;
    line: number;
    request: string;
    success: boolean;
    status?: number | null;
    time_ms: number;
    asserts: { line: number; success: boolean; message?: string }[];
    captures: { name: string; value: string }[];
    response?: { content_type?: string; headers?: { name: string; value: string }[]; body?: unknown; body_ref?: string };
}

/** A cached result as a run result, for the gutter, the response viewer and comparisons. */
export function fromCache(e: CacheEntry, body = e.response?.body): HurlEntryResult {
    const [method, ...url] = e.request.split(' ');
    return {
        index: e.index,
        line: e.line,
        calls: e.status == null ? [] : [{
            request: { method, url: url.join(' '), headers: [] },
            response: {
                http_version: '',
                status: e.status,
                headers: e.response?.headers ?? [],
                bodyText: body === undefined || body === null ? undefined : typeof body === 'string' ? body : JSON.stringify(body)
            },
            timings: {}
        }],
        captures: e.captures,
        asserts: e.asserts,
        time: e.time_ms,
        curl_cmd: ''
    };
}

const CACHE_DIR = `${path.sep}.hurl${path.sep}cache${path.sep}`;

/** The project folder and `.hurl` file a `.hurl/cache/<file>.json` belongs to. */
export function cacheSource(cacheFile: string): { root: string; source: string } | undefined {
    const at = cacheFile.indexOf(CACHE_DIR);
    if (at < 0 || !cacheFile.endsWith('.hurl.json')) {
        return undefined;
    }
    const root = cacheFile.slice(0, at);
    const rel = cacheFile.slice(at + CACHE_DIR.length).replace(/\.json$/, '');
    // An agent's scratch requests (`.hurl/cache/mcp/`) are no file of the project.
    if (rel.split(/[\\/]/).includes('.hurl')) {
        return undefined;
    }
    return { root, source: path.join(root, rel) };
}

/** The results a run outside the editor left in a cache file, as a run result. */
export function cachedRun(source: string, doc: { success?: boolean; time_ms?: number; entries?: CacheEntry[] }, finishedAt = new Date()): RunResult {
    const entries = (doc.entries ?? []).map((e) => fromCache(e));
    return {
        file: source,
        exitCode: entries.some(entryFailed) ? 4 : 0,
        files: [{ filename: path.basename(source), entries, success: !entries.some(entryFailed), time: doc.time_ms ?? 0, cookies: [] }],
        stderr: '',
        finishedAt,
        ran: {},
        outside: true
    };
}

/**
 * Adds a run's results for one file to the latest results by request line. A run of the
 * whole file, or of every request up to a line, also drops the older results of requests
 * it didn't reach (it stopped at a failure): they would read as results of this run.
 */
export function applyRun(latest: Map<number, HurlEntryResult>, result: Pick<RunResult, 'ran'>, entries: HurlEntryResult[]): void {
    if (result.ran && result.ran.atLine === undefined) {
        const upTo = result.ran.toLine ?? Infinity;
        for (const line of [...latest.keys()].filter((l) => l <= upTo)) {
            latest.delete(line);
        }
    }
    for (const e of entries) {
        latest.set(e.line, e);
    }
}

/** How a run of a file went, for a list of runs: `3 requests, all passed` or `1 of 3 failed`. */
export function runOutcome(entries: { calls: unknown[]; asserts: { success: boolean }[]; skipped?: string }[]): string {
    const n = entries.length;
    const ko = entries.filter(entryFailed).length;
    return ko ? `$(error) ${ko} of ${n} failed` : `$(pass) ${n} request${n === 1 ? '' : 's'}, all passed`;
}

/** The lines of a request that make what is sent: from its request line to its `HTTP` line. */
export function requestText(text: string, line1: number): string | undefined {
    const e = parseEntries(text).find((x) => x.line === line1 - 1);
    return e && text.split(/\r?\n/).slice(e.line, e.statusLine ?? e.endLine + 1).join('\n').trimEnd();
}

/**
 * Where each request line of `before` is in `after` (1-based), for results that follow
 * their requests through edits. Outside the edited lines, requests move by the lines added
 * or removed. Among them, requests pair up by their text, or in order when as many are
 * left; one that was deleted has no line.
 */
export function followRequests(before: string, after: string): Map<number, number> {
    const a = before.split(/\r?\n/);
    const b = after.split(/\r?\n/);
    let top = 0;
    while (top < a.length && top < b.length && a[top] === b[top]) {
        top++;
    }
    let bottom = 0;
    while (bottom < a.length - top && bottom < b.length - top && a[a.length - 1 - bottom] === b[b.length - 1 - bottom]) {
        bottom++;
    }
    const to = new Map<number, number>();
    const was = parseEntries(before).map((e) => e.line);
    const is = new Set(parseEntries(after).map((e) => e.line));
    for (const l of was) {
        const at = l < top ? l : l >= a.length - bottom ? l + b.length - a.length : -1;
        // An edit elsewhere can turn a request into text: a ``` opened above it.
        if (is.has(at)) {
            to.set(l + 1, at + 1);
            is.delete(at);
        }
    }
    let from = was.filter((l) => l >= top && l < a.length - bottom);
    let into = [...is].filter((l) => l >= top && l < b.length - bottom);
    for (const l of from) {
        const same = into.find((i) => b[i].trim() === a[l].trim());
        if (same !== undefined) {
            to.set(l + 1, same + 1);
            into = into.filter((i) => i !== same);
        }
    }
    from = from.filter((l) => !to.has(l + 1));
    if (from.length === into.length) {
        from.forEach((l, i) => to.set(l + 1, into[i] + 1));
    }
    return to;
}

/** A result whose request is now at `line1`, with its asserts' lines moved along. */
export function movedResult(r: HurlEntryResult, line1: number): HurlEntryResult {
    const by = line1 - r.line;
    return by === 0 ? r : { ...r, line: line1, asserts: r.asserts.map((a) => ({ ...a, line: a.line + by })) };
}

/** A request's method and URL without its query, to recognize it in another run. */
function requestKey(e: HurlEntryResult | undefined): string | undefined {
    const req = e?.calls[0]?.request;
    return req && `${req.method} ${req.url.replace(/[?#].*$/, '')}`;
}

/**
 * The entry of another run that is the same request as `wanted`. Lines move as a file is
 * edited, so the one on the same line counts unless it sent something else and one with
 * the same method and URL is nearby (the nearest wins).
 */
export function sameRequest(entries: HurlEntryResult[], wanted: HurlEntryResult): HurlEntryResult | undefined {
    const key = requestKey(wanted);
    const there = entries.find((e) => e.line === wanted.line);
    if (!key || requestKey(there) === key) {
        return there;
    }
    const [nearest] = entries
        .filter((e) => requestKey(e) === key)
        .sort((a, b) => Math.abs(a.line - wanted.line) - Math.abs(b.line - wanted.line));
    const method = requestKey(there)?.split(' ')[0];
    return nearest ?? (method === undefined || method === key.split(' ')[0] ? there : undefined);
}

/**
 * The 1-based line where a recorded request is in the file's text now. Undefined when it is
 * gone: what stands on its old line may be another request, even one that deletes something.
 */
export function requestLineNow(text: string, recorded: HurlEntryResult): number | undefined {
    const req = recorded.calls[0]?.request;
    const entries = parseEntries(text);
    const there = entries.find((e) => e.line + 1 === recorded.line);
    if (!req) {
        return there && recorded.line;
    }
    const sent = req.url.replace(/[?#].*$/, '');
    const matches = entries.filter((e) => {
        const url = e.url.replace(/[?#].*$/, '').split(/\{\{.*?\}\}/).map((s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('.*');
        return e.method === req.method && new RegExp(`^${url}/?$`).test(sent);
    });
    const [nearest] = matches.sort((a, b) => Math.abs(a.line + 1 - recorded.line) - Math.abs(b.line + 1 - recorded.line));
    // A hook can change the URL, so the same method on the same line is still the request.
    return nearest ? nearest.line + 1 : there?.method === req.method ? recorded.line : undefined;
}
