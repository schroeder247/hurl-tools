/** Run results without VS Code: what cached and recorded results mean. Unit tested. */
import * as path from 'path';
import type { HurlEntryResult, RunResult } from './run';

/** A request that failed: not sent (and not skipped by a hook), or with a failed assert. */
export function entryFailed(e: { calls: unknown[]; asserts: { success: boolean }[]; skipped?: string }): boolean {
    return !e.skipped && (e.calls.length === 0 || e.asserts.some((a) => !a.success));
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
