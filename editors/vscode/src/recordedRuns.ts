/** Reads the runs `hurl-tools` records in `.hurl/history/`, with their logs. */
import * as fs from 'fs';
import * as path from 'path';
import { parseJson } from './json';
import type { HurlEntryResult } from './run';
import { buildLog, linkLog, parseLog, RunLog, runLogOf } from './runLog';
import { CacheEntry, fromCache, settleRetries } from './runResults';

const HISTORY = path.join('.hurl', 'history');

/** The trace and the log hurl-tools writes next to a recorded run, `<stamp>.json`. */
export const runTracePath = (runFile: string) => runFile.replace(/\.json$/, '.trace.jsonl');
export const runLogPath = (runFile: string) => runFile.replace(/\.json$/, '.log.jsonl');

/** A recorded run's results, with each body read back from `bodies/`, and its log. */
export function readRecordedRun(root: string, file: string): HurlEntryResult[] {
    const stored = (ref: string | undefined): unknown => {
        try {
            return ref && /^[0-9a-f]+$/.test(ref) ? parseJson(fs.readFileSync(path.join(root, HISTORY, 'bodies', `${ref}.json`), 'utf8')) : undefined;
        } catch {
            return undefined;
        }
    };
    let entries: HurlEntryResult[];
    try {
        const doc = parseJson(fs.readFileSync(file, 'utf8')) as { entries?: CacheEntry[] };
        entries = (doc.entries ?? []).map((e) => fromCache(e, e.response?.body_ref ? stored(e.response.body_ref) : e.response?.body));
    } catch {
        return [];
    }
    try {
        const log = parseLog(fs.readFileSync(runLogPath(file), 'utf8'));
        if (log) {
            for (const { response } of log.steps.flatMap((s) => s.entry?.calls ?? [])) {
                const body = stored((response as { body_ref?: string }).body_ref);
                if (body !== undefined) {
                    response.bodyText = typeof body === 'string' ? body : JSON.stringify(body);
                }
            }
            buildLog(path.join(root, path.relative(path.join(root, HISTORY), path.dirname(file))), root, log, entries);
        }
    } catch {
        // Recorded by an older hurl-tools: it has no log.
    }
    let source: string | undefined;
    try {
        source = fs.readFileSync(path.join(root, path.relative(path.join(root, HISTORY), path.dirname(file))), 'utf8');
    } catch {
        // The .hurl file is gone.
    }
    return settleRetries(entries, source);
}

/**
 * The log of the run a result came from. A result read from `.hurl/cache/` (a run in a
 * terminal, or before the editor opened) finds it in the recorded run it is of: one of the
 * latest, with the same status and time for the request.
 */
export function logOf(file: string, root: string, result: HurlEntryResult): { log: RunLog; id: number } | undefined {
    const known = runLogOf(result);
    if (known) {
        return known;
    }
    const dir = path.join(root, HISTORY, path.relative(root, file));
    let runs: string[];
    try {
        runs = fs.readdirSync(dir).filter((f) => f.endsWith('.log.jsonl')).sort().reverse().slice(0, 5);
    } catch {
        return undefined;
    }
    const status = result.calls.at(-1)?.response.status;
    for (const f of runs) {
        const same = readRecordedRun(root, path.join(dir, f.replace(/\.log\.jsonl$/, '.json')))
            .find((e) => e.index === result.index && e.time === result.time && e.calls.at(-1)?.response.status === status);
        const found = same && runLogOf(same);
        if (found) {
            linkLog(result, found.log, found.id);
            return found;
        }
    }
    return undefined;
}
