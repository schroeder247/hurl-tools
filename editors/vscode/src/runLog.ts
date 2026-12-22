/**
 * The run log: every request a run sent, in order, and where each part of it came from:
 * written in the file, or put there by a script, `auth`, a cookie or Hurl itself. This
 * reads the log `hurl-tools run --json` gives (`log` of a file) or a recorded run keeps
 * (`<stamp>.log.jsonl`), and turns it into rows for the Log tab and the text document. No
 * `vscode` import, so it is unit-tested with plain mocha.
 */
import { parseJson } from './json';
import type { HurlEntryResult } from './run';

/** What put a value where it is. `kind` decides which of the other fields it has. */
export interface By {
    kind: 'file' | 'script' | 'auth' | 'settings' | 'response' | 'jar' | 'variable' | 'call' | 'hand' | 'hurl';
    script?: string;
    line?: number;
    /** The step (`_login.hurl#login`) or the settings layer (`.hurl/.env`). */
    from?: string;
    /** An earlier run did it. */
    earlier?: boolean;
}
export type PartOp = 'written' | 'added' | 'changed' | 'removed';
export interface Part {
    part: 'method' | 'url' | 'query' | 'header' | 'cookie' | 'body';
    name?: string;
    value?: string;
    before?: string;
    op: PartOp;
    by: By;
    /** The full size of a body whose `value` is not all of it. */
    size?: number;
}
export interface UsedVariable { name: string; value?: unknown; by: By }
export interface Effect {
    what: 'variable' | 'saved' | 'secret' | 'cookie';
    op: 'set' | 'delete' | 'clear';
    name: string;
    value?: unknown;
    before?: unknown;
    by: By;
}
export interface LogStep {
    id: number;
    parent?: number;
    calledBy?: By;
    key?: string;
    phase?: string;
    file: string;
    index: number;
    line: number;
    name?: string;
    attempt: number;
    retriedBy?: By;
    endedBy?: By;
    sent: Part[];
    variables?: UsedVariable[];
    effects?: Effect[];
    /** The position of its result among the file's entries, or the result itself. */
    result?: number;
    entry?: HurlEntryResult;
}
export interface FileLog { steps: LogStep[]; dropped?: number }

/** One step with its result found and its place in the list. */
export interface LogNode {
    step: LogStep;
    entry: HurlEntryResult | undefined;
    /** `2` for the second request of the file; none for one that a hook ran. */
    number?: number;
    /** 0 for the file's own requests, 1 for those its hooks ran, and so on. */
    depth: number;
}
/** The log of one file's run. */
export interface RunLog {
    /** The .hurl file that ran, and the folder its paths are relative to. */
    file: string;
    root: string;
    nodes: LogNode[];
    /** Steps that were not kept, in a run with very many. */
    dropped: number;
}

/** What each result's run looked like, by its calls: they stay the same when a result moves. */
const LOGS = new WeakMap<object, { log: RunLog; id: number }>();

export function runLogOf(result: HurlEntryResult): { log: RunLog; id: number } | undefined {
    return LOGS.get(result.calls);
}

export function linkLog(result: HurlEntryResult, log: RunLog, id: number): void {
    LOGS.set(result.calls, { log, id });
}

export function buildLog(file: string, root: string, log: FileLog, entries: HurlEntryResult[]): RunLog {
    const depth = new Map<number, number>();
    const run: RunLog = { file, root, nodes: [], dropped: log.dropped ?? 0 };
    // Children come right after their parent: ids are in the order requests started.
    for (const step of log.steps) {
        const d = step.parent === undefined ? 0 : (depth.get(step.parent) ?? 0) + 1;
        depth.set(step.id, d);
        const entry = step.entry ? { ...step.entry, captures: step.entry.captures ?? [], asserts: step.entry.asserts ?? [], calls: step.entry.calls ?? [], curl_cmd: step.entry.curl_cmd ?? '' }
            : step.result !== undefined ? entries[step.result] : undefined;
        run.nodes.push({ step, entry, depth: d, number: d === 0 ? step.index : undefined });
        if (entry) {
            linkLog(entry, run, step.id);
        }
    }
    return run;
}

/** The log a recorded run keeps next to it, one step per line; undefined when it has none. */
export function parseLog(text: string): FileLog | undefined {
    const log: FileLog = { steps: [] };
    for (const line of text.split('\n')) {
        if (!line.trim()) {
            continue;
        }
        try {
            const doc = parseJson(line) as LogStep & { dropped?: number };
            if (Array.isArray(doc.sent)) {
                log.steps.push(doc);
            } else if (typeof doc.dropped === 'number') {
                log.dropped = doc.dropped;
            }
        } catch {
            // A torn line: the others still say what happened.
        }
    }
    return log.steps.length ? log : undefined;
}

export const show = (v: unknown): string => (typeof v === 'string' ? v : JSON.stringify(v) ?? '');

/** Where a value came from, in words: `sign.js:4`, `.hurl/.env`, `set by _login.hurl#login`. */
export function byText(by: By): string {
    const at = (name: string) => `${name}${by.line ? `:${by.line}` : ''}`;
    const text = ((): string => {
        switch (by.kind) {
            case 'file': return by.line ? `line ${by.line}` : 'written';
            case 'script': return at(by.script ?? 'a script');
            case 'call': return `vars of hurl.run, ${at(by.script ?? 'a script')}`;
            case 'auth': return 'auth in settings.json';
            case 'settings': return 'settings.json';
            case 'response': return `set by ${stepName(by.from)}`;
            case 'jar': return 'cookie jar';
            case 'variable': return by.from === 'function' ? 'Hurl function' : by.from ?? 'variable';
            case 'hand': return 'set by hand';
            case 'hurl': return 'added by Hurl';
        }
    })();
    return by.earlier ? `${text}, in an earlier run` : text;
}

/** `/w/api/_login.hurl#login` → `_login.hurl#login`. */
function stepName(step: string | undefined): string {
    return (step ?? 'a response').split(/[\\/]/).pop() ?? '';
}

/** A row of a step: what happened, and what did it. */
export interface Row {
    op: '+' | '~' | '-' | ' ';
    /** `Header`, `Cookie`, `Set variable`... */
    what: string;
    name: string;
    value?: string;
    before?: string;
    by: By;
}

const OPS = { added: '+', changed: '~', removed: '-', written: ' ' } as const;
const WHAT = { method: 'Method', url: 'URL', query: 'Query', header: 'Header', cookie: 'Cookie', body: 'Body' } as const;

const isHurls = (p: Part): boolean => p.op === 'added' && p.by.kind === 'hurl';

/** The parts of a step's request as rows: everything but the body and what Hurl always adds. */
export function requestRows(step: LogStep): Row[] {
    return step.sent
        .filter((p) => p.part !== 'body' && !isHurls(p) && !((p.part === 'method' || p.part === 'url' || p.part === 'query') && p.op === 'written'))
        .map((p) => ({ op: OPS[p.op], what: WHAT[p.part], name: p.name ?? '', value: p.value, before: p.before, by: p.by }));
}

/** The headers Hurl puts on every request (Host, Accept...). */
export function hurlHeaders(step: LogStep): Part[] {
    return step.sent.filter(isHurls);
}

/** What the step's hooks and response left behind: variables, cookies, saved secrets. */
export function resultRows(node: LogNode): Row[] {
    const rows: Row[] = [];
    const response: By = { kind: 'response', from: `${node.step.file}#${node.step.name ?? node.step.index}` };
    for (const c of node.entry?.calls.flatMap((x) => x.response.cookies ?? []) ?? []) {
        rows.push({ op: '+', what: 'Set cookie', name: String(c.name ?? ''), value: String(c.value ?? ''), by: response });
    }
    for (const c of node.entry?.captures ?? []) {
        rows.push({ op: '+', what: 'Captured', name: c.name, value: show(c.value), by: response });
    }
    for (const e of node.step.effects ?? []) {
        rows.push({
            op: e.op !== 'set' ? '-' : e.before !== undefined ? '~' : '+',
            what: `${e.what === 'saved' ? 'Saved' : e.op === 'set' ? 'Set' : 'Deleted'} ${e.what === 'saved' ? 'variable' : e.what}`,
            name: e.op === 'clear' ? 'every cookie' : e.name,
            value: e.what === 'secret' ? undefined : e.value === undefined ? undefined : show(e.value),
            before: e.before === undefined ? undefined : show(e.before),
            by: e.by
        });
    }
    return rows;
}

/** How a step came to run or not, as notes with what did it. */
export function stepNotes(step: LogStep): { text: string; by?: By }[] {
    const notes: { text: string; by?: By }[] = [];
    if (step.calledBy) {
        notes.push({ text: `run by${step.phase ? ` @${step.phase}` : ''}`, by: step.calledBy });
    }
    if (step.attempt > 1) {
        notes.push({ text: `try ${step.attempt}` });
    }
    if (step.retriedBy) {
        notes.push({ text: 'sent again by', by: step.retriedBy });
    }
    if (step.endedBy) {
        notes.push({ text: step.sent.length ? 'run stopped by' : 'skipped by', by: step.endedBy });
    }
    return notes;
}

/** How many parts of the request are not as the file has them. */
export function changes(step: LogStep): { added: number; changed: number; removed: number } {
    const n = (op: PartOp) => step.sent.filter((p) => p.op === op && !isHurls(p)).length;
    return { added: n('added'), changed: n('changed'), removed: n('removed') };
}

const pretty = (body: string): string => {
    try {
        return JSON.stringify(parseJson(body), null, 2);
    } catch {
        return body;
    }
};

const bodySize = (p: Part): string => `(${p.size} bytes, not text)`;

/** The request as text, as the file has it and as it was sent, for a side-by-side diff. */
export function requestSides(step: LogStep): { written: string; sent: string } {
    const side = (sent: boolean): string => {
        const of = (p: Part) => (sent ? p.value : p.op === 'written' ? p.value : p.before);
        const has = (p: Part) => (sent ? p.op !== 'removed' : p.op !== 'added');
        const one = (part: Part['part']) => step.sent.filter((p) => p.part === part && has(p));
        const url = of(one('url')[0] ?? { part: 'url', op: 'written', by: { kind: 'file' } }) ?? '';
        const changedQuery = step.sent.some((p) => p.part === 'query' && p.op !== 'written');
        const lines = [`${of(one('method')[0] ?? { part: 'method', op: 'written', by: { kind: 'file' } }) ?? ''} ${changedQuery ? url.replace(/\?[^#]*/, '') : url}`.trim()];
        const list = (title: string, parts: Part[], sep = ': ') => {
            if (parts.length) {
                lines.push(...(title ? [title] : []), ...parts.map((p) => `${p.name}${sep}${of(p) ?? ''}`));
            }
        };
        list('', one('header').filter((p) => !isHurls(p)));
        if (changedQuery) {
            list('[Query]', one('query'));
        }
        list('[Cookies]', one('cookie'));
        const body = one('body')[0];
        if (body) {
            const text = of(body);
            lines.push('', text !== undefined ? pretty(text) + (sent && body.size ? `\n(${body.size} bytes in all)` : '') : bodySize(body));
        }
        return lines.join('\n') + '\n';
    };
    return { written: side(false), sent: side(true) };
}

/** Lines of `before` and `after` as a diff; undefined when it would be too large to be read. */
export function lineDiff(before: string, after: string): { op: '+' | '-' | ' '; text: string }[] | undefined {
    const a = pretty(before).split('\n');
    const b = pretty(after).split('\n');
    if (a.length > 400 || b.length > 400) {
        return undefined;
    }
    // Longest common subsequence, from the end.
    const n = Array.from({ length: a.length + 1 }, () => new Uint16Array(b.length + 1));
    for (let i = a.length - 1; i >= 0; i--) {
        for (let j = b.length - 1; j >= 0; j--) {
            n[i][j] = a[i] === b[j] ? n[i + 1][j + 1] + 1 : Math.max(n[i + 1][j], n[i][j + 1]);
        }
    }
    const out: { op: '+' | '-' | ' '; text: string }[] = [];
    let i = 0;
    let j = 0;
    while (i < a.length || j < b.length) {
        if (i < a.length && j < b.length && a[i] === b[j]) {
            out.push({ op: ' ', text: a[i++] });
            j++;
        } else if (i < a.length && (j >= b.length || n[i + 1][j] >= n[i][j + 1])) {
            out.push({ op: '-', text: a[i++] });
        } else {
            out.push({ op: '+', text: b[j++] });
        }
    }
    return out;
}

/** The method and URL a step sent, as its log has them. */
export function requestLine(step: LogStep, entry?: HurlEntryResult): { method: string; url: string } {
    const of = (part: Part['part']) => step.sent.find((p) => p.part === part)?.value;
    const call = entry?.calls[0]?.request;
    return { method: of('method') ?? call?.method ?? '', url: of('url') ?? call?.url ?? '' };
}

/** The body part of a step's request, if it sent one. */
export function bodyPart(step: LogStep): Part | undefined {
    return step.sent.find((p) => p.part === 'body');
}

/** The whole log as text, for a read-only editor: to search, copy or save. */
export function logText(log: RunLog): string {
    const out: string[] = [];
    for (const node of log.nodes) {
        const { step, entry, depth, number } = node;
        const pad = '    '.repeat(depth);
        const { method, url } = requestLine(step, entry);
        const status = entry?.calls.at(-1)?.response.status;
        const notes = stepNotes(step).map((n) => `${n.text}${n.by ? ` ${byText(n.by)}` : ''}`);
        const head = `${number ?? '↳'}${step.name ? ` ${step.name}` : ''}  ${`${method} ${url}`.trim() || 'not sent'}  ${status ?? (step.sent.length ? 'no response' : '')}`.trimEnd();
        out.push(`${pad}${head}${notes.length ? `  (${notes.join(', ')})` : ''}  ${stepName(step.file)}:${step.line}`);
        const row = (r: Row) => {
            const value = r.op === '-' ? r.before : r.op === '~' && r.before !== undefined ? `${r.before} → ${r.value ?? ''}` : r.value;
            const text = `${r.what} ${r.name}${value !== undefined ? `${r.name ? ': ' : ''}${value}` : ''}`.replace(/ +/, ' ');
            out.push(`${pad}  ${r.op} ${text.replace(/\r?\n/g, ' ')}   ← ${byText(r.by)}`);
        };
        requestRows(step).forEach(row);
        const body = bodyPart(step);
        if (body && body.op !== 'written') {
            out.push(`${pad}  ${OPS[body.op]} Body   ← ${byText(body.by)}`);
            const lines = body.value === undefined ? [{ op: ' ', text: bodySize(body) }]
                : lineDiff(body.before ?? '', body.value) ?? body.value.split('\n').map((text) => ({ op: '+', text }));
            out.push(...lines.filter((l) => l.text || l.op !== '-').map((l) => `${pad}      ${l.op} ${l.text}`));
        }
        resultRows(node).forEach(row);
        for (const a of entry?.asserts.filter((x) => !x.success) ?? []) {
            out.push(`${pad}  ! line ${a.line}: ${(a.message ?? 'failed').replace(/\s*\r?\n\s*/g, ' ')}`);
        }
        out.push('');
    }
    if (log.dropped) {
        out.push(`${log.dropped} more requests ran; the log keeps the first ${log.nodes.length}.`, '');
    }
    return out.join('\n');
}
