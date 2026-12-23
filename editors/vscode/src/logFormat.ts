/**
 * Plain-text rendering of a run for the "Hurl" output channel, in the style of other HTTP
 * tools' logs: each request and response with headers and body, then asserts and
 * captures. Pure, so it is unit tested without VS Code.
 */
import { perLine } from './assertText';
import { parseJson } from './json';

export interface LogHeader { name: string; value: string }
export interface LogCall {
    request: { method: string; url: string; headers: LogHeader[] };
    response: { http_version: string; status: number; headers: LogHeader[]; bodyText?: string; bodyBase64?: string };
}
export interface LogEntry {
    line: number;
    calls: LogCall[];
    captures: { name: string; value: unknown }[];
    asserts: { line: number; success: boolean; message?: string; test?: string }[];
    time: number;
    skipped?: string;
    retries?: number;
}
export interface LogRun {
    file: string;
    exitCode: number;
    files: { entries: LogEntry[] }[];
    stderr: string;
    finishedAt: Date;
}

/** Bodies longer than this are cut in the log; the response viewer shows them whole. */
export const MAX_BODY = 8 * 1024;

export function summarize(run: LogRun): { requests: number; failed: number; time: number } {
    const entries = run.files.flatMap((f) => f.entries);
    const failed = entries.filter((e) => !e.skipped && (e.calls.length === 0 || e.asserts.some((a) => !a.success))).length;
    return { requests: entries.length, failed, time: entries.reduce((t, e) => t + e.time, 0) };
}

export function formatRun(run: LogRun, label: string, opts: { headers?: boolean; bodies?: boolean; bodyLines?: number } = {}): string {
    const showHeaders = opts.headers ?? true;
    const showBodies = opts.bodies ?? true;
    const out: string[] = [];
    const { requests, failed, time } = summarize(run);
    const when = run.finishedAt.toLocaleTimeString();
    out.push(`━━━ ${label} · ${when} ━━━`);
    for (const f of run.files) {
        for (const e of f.entries) {
            if (e.skipped) {
                out.push('');
                out.push(`- skipped (line ${e.line}): ${e.skipped}`);
            }
            for (const c of e.calls) {
                out.push('');
                out.push(`> ${c.request.method} ${c.request.url}    (line ${e.line})`);
                if (showHeaders) {
                    c.request.headers.forEach((h) => out.push(`> ${h.name}: ${h.value}`));
                }
                out.push(`< ${c.response.http_version} ${c.response.status}`);
                if (showHeaders) {
                    c.response.headers.forEach((h) => out.push(`< ${h.name}: ${h.value}`));
                }
                if (showBodies) {
                    const body = bodyOf(c.response, opts.bodyLines);
                    if (body) {
                        out.push('');
                        out.push(body);
                    }
                }
            }
            for (const a of perLine(e.asserts)) {
                const what = a.test !== undefined ? `test "${a.test}"` : 'assert';
                out.push(a.success ? `  ✓ ${what}, line ${a.line}` : `  ✗ ${what}, line ${a.line}: ${gist(a.message)}`);
            }
            for (const c of e.captures) {
                out.push(`  ⇢ captured ${c.name} = ${short(c.value)}`);
            }
            out.push(`  ${e.time} ms${e.retries ? ` (after ${e.retries} ${e.retries === 1 ? 'retry' : 'retries'})` : ''}`);
        }
    }
    const errors = run.stderr.trim();
    if (errors) {
        out.push('');
        out.push(errors);
    }
    out.push('');
    out.push(
        requests === 0
            ? `✗ Nothing ran (exit code ${run.exitCode})`
            : `${failed ? '✗' : '✓'} ${requests} request${requests === 1 ? '' : 's'}, ${failed ? `${failed} failed` : 'all passed'}${skippedCount(run) ? `, ${skippedCount(run)} skipped` : ''}, ${time} ms`
    );
    out.push('');
    return out.join('\n');
}

/**
 * One line for an assert's message: Hurl's whole error block (snippet, carets) is
 * already in the log once, under the run.
 */
export function gist(message: string | undefined): string {
    if (!message) {
        return 'failed';
    }
    const lines = message.split('\n');
    const title = lines[0].replace(/^error:\s*/, '').trim();
    const side = (name: string) => lines.map((l) => new RegExp(`^\\s*\\d*\\s*\\|\\s*${name}:\\s*(.*)$`).exec(l)?.[1]).find((v) => v !== undefined);
    const actual = side('actual');
    const expected = side('expected');
    if (actual !== undefined && expected !== undefined) {
        return `${title}: actual ${actual.trim()}, expected ${expected.trim()}`;
    }
    const caret = lines.map((l) => /\|\s*\^+\s*(.+)$/.exec(l)?.[1]).find((v) => v !== undefined);
    return caret ? `${title}: ${caret.trim()}` : title;
}

function skippedCount(run: LogRun): number {
    return run.files.flatMap((f) => f.entries).filter((e) => e.skipped).length;
}

/** The body as logged: JSON pretty-printed, cut after `maxLines` lines (0 or unset: whole) and MAX_BODY characters. */
function bodyOf(r: LogCall['response'], maxLines?: number): string | undefined {
    if (r.bodyText !== undefined && r.bodyText !== '') {
        let text = r.bodyText;
        const type = r.headers.find((h) => h.name.toLowerCase() === 'content-type')?.value ?? '';
        if (type.includes('json')) {
            try {
                text = JSON.stringify(parseJson(text), null, 2);
            } catch {
                // Not valid JSON: log it as it came.
            }
        }
        const lines = maxLines && maxLines > 0 ? text.split('\n') : [];
        if (maxLines && lines.length > maxLines) {
            const more = lines.length - maxLines;
            const kept = lines.slice(0, maxLines).join('\n');
            // Lines can be long too.
            if (kept.length <= MAX_BODY) {
                return `${kept}\n… ${more} more line${more === 1 ? '' : 's'} (the response viewer shows all of it; "hurl.log.bodyLines" sets how many are logged)`;
            }
        }
        return text.length > MAX_BODY ? `${text.slice(0, MAX_BODY)}\n… (${text.length - MAX_BODY} more characters; open the response viewer for all of it)` : text;
    }
    if (r.bodyBase64) {
        return `(binary body, ${Math.floor((r.bodyBase64.length * 3) / 4)} bytes)`;
    }
    return undefined;
}

function short(v: unknown): string {
    const s = typeof v === 'string' ? JSON.stringify(v) : JSON.stringify(v) ?? String(v);
    return s.length > 120 ? `${s.slice(0, 117)}...` : s;
}

/** A problem from a run, for the Problems panel. Lines and columns are 0-based. */
export interface RunProblem {
    /** The file Hurl named, when it did: a script may have run another one. */
    file?: string;
    line: number;
    column: number;
    message: string;
}

/**
 * Problems in Hurl's error report: each `error:` block with its `--> file:line:col`
 * location and its detail lines (actual and expected values, causes). `retry:` blocks,
 * attempts that an @onError script retried, are not problems.
 */
export function parseProblems(stderr: string): RunProblem[] {
    const problems: RunProblem[] = [];
    let current: RunProblem | undefined;
    let title = '';
    for (const raw of stderr.split(/\r?\n/)) {
        // `retry:` is an attempt an @onError script retried: not a problem, so its
        // location and details are skipped.
        const err = /^(error|retry):\s*(.*)$/.exec(raw.trim());
        if (err) {
            if (current) {
                problems.push(current);
            }
            current = undefined;
            title = err[1] === 'error' ? err[2] : '';
            continue;
        }
        // A hook's failure has a line only.
        const at = /^\s*-->\s+(.*?):(\d+)(?::(\d+))?\s*$/.exec(raw);
        if (at && title) {
            current = { file: at[1], line: Math.max(Number(at[2]) - 1, 0), column: Math.max(Number(at[3] ?? 1) - 1, 0), message: title };
            continue;
        }
        const detail = /^\s+\|\s{2,}(\S.*)$/.exec(raw);
        if (detail && current) {
            current.message += `\n${detail[1].trim()}`;
        }
    }
    if (current) {
        problems.push(current);
    }
    return problems.map((p) => ({ ...p, message: explainError(p.message) }));
}

/** Problems from a run: Hurl's report, else the failed asserts in its JSON result. */
export function runProblems(run: LogRun): RunProblem[] {
    // Hurl reports every failed attempt, also those an onError handler retried until the
    // request passed, or skipped: those requests have no problem.
    const entries = run.files.flatMap((f) => f.entries).sort((a, b) => a.line - b.line);
    const owner = (line0: number) => entries.filter((e) => e.line - 1 <= line0).at(-1);
    const settled = (e: LogEntry | undefined) => !!e && (!!e.skipped || ((e.retries ?? 0) > 0 && e.calls.length > 0 && e.asserts.every((a) => a.success)));
    // Hurl names a file as it was given: absolute, or from the project's folder.
    const slashes = (f: string) => f.replace(/\\/g, '/').replace(/^(\.\/)+/, '');
    const file = slashes(run.file);
    const own = (p: RunProblem) => p.file === undefined || file === slashes(p.file) || file.endsWith(`/${slashes(p.file)}`);
    const all = parseProblems(run.stderr);
    // Those in files a script ran are on their own lines there.
    const others = run.exitCode === 0 ? [] : all.filter((p) => !own(p));
    const reported = all.filter((p) => own(p) && !settled(owner(p.line)));
    if (reported.length) {
        return [...reported.map(({ line, column, message }) => ({ line, column, message })), ...others];
    }
    // A skipped request (an onError `skip` after failed attempts) keeps its last attempt's
    // asserts in the report, but it is not a failure.
    return [...run.files.flatMap((f) => f.entries.filter((e) => !e.skipped).flatMap((e) =>
        e.asserts.filter((a) => !a.success).map((a) => ({ line: Math.max(a.line - 1, 0), column: 0, message: a.message ?? 'Assert failed' }))
    )), ...others];
}

/** Hurl/curl errors that say what failed but not why, with what to do about it. */
const HINTS: [RegExp, string][] = [
    [
        /URL rejected|Malformed input to a URL/i,
        'A value in the URL needs encoding (a space, quote, & or #). Move the query parameters to [Query], which encodes them: use the quick fix on the request line.'
    ]
];

/** `message` with a hint line added when it is one of the errors in HINTS. */
export function explainError(message: string): string {
    const hint = HINTS.find(([re]) => re.test(message))?.[1];
    return hint && !message.includes(hint) ? `${message}\n${hint}` : message;
}
