import { spawn } from 'child_process';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import * as vscode from 'vscode';
import { parseJson } from './json';
import { explainError } from './logFormat';
import { buildLog, FileLog } from './runLog';
import { ToolCommand } from './server';
import { applyRun, CacheEntry, cachedRun, cacheSource, entryFailed, followRequests, fromCache, movedResult, requestText, settleRetries } from './runResults';
import { ensureTrusted, proxyEnv, RESTRICTED_MESSAGE } from './trust';

export { CacheEntry, cachedRun, cacheSource, entryFailed, fromCache };

/** Shapes of `hurl-tools run --json` (version 1). Fields follow Hurl's JSON report. */
export interface HurlHeader { name: string; value: string }
export interface HurlCertificate {
    subject?: string;
    issuer?: string;
    start_date?: string;
    expire_date?: string;
    serial_number?: string;
    subject_alt_name?: string;
    /** The certificate in PEM. */
    value?: string;
}
export interface HurlCall {
    request: { method: string; url: string; headers: HurlHeader[]; query_string?: HurlHeader[] };
    response: {
        http_version: string;
        status: number;
        headers: HurlHeader[];
        cookies?: Record<string, unknown>[];
        bodyText?: string;
        bodyBase64?: string;
        /** Set when the body was cut for the editor: its full size in bytes. */
        bodyTruncated?: number;
        /** The server's TLS certificate, on HTTPS calls. Dates are like `2026-01-10 08:29:52 UTC`. */
        certificate?: HurlCertificate;
    };
    timings: Record<string, number | string>;
}
export interface HurlAssert {
    line: number;
    success: boolean;
    message?: string;
    /** A script hook's `test()`: its name. `line` is the hook's `# @before`/`# @after` line. */
    test?: string;
}
export interface HurlEntryResult {
    index: number;
    /** 1-based line of the entry's request line. */
    line: number;
    calls: HurlCall[];
    captures: { name: string; value: unknown }[];
    asserts: HurlAssert[];
    time: number;
    curl_cmd: string;
    /** Why the request was not sent or counts as skipped: a hook's `skip()`/`hurl.stop()` or an onError handler's `skip`. */
    skipped?: string;
    /** How many times an onError handler had the request run again before this result. */
    retries?: number;
}

export interface HurlFileResult {
    filename: string;
    entries: HurlEntryResult[];
    success: boolean;
    time: number;
    cookies: Record<string, unknown>[];
    /** Every step of the run, those its hooks made too, and what put each part in. */
    log?: FileLog;
}
export interface RunResult {
    file: string;
    exitCode: number;
    files: HurlFileResult[];
    /** Hurl's error report (parse errors, connection errors, failed asserts). */
    stderr: string;
    finishedAt: Date;
    /**
     * What the run was asked to run: one request (`atLine`), every request up to a line
     * (`toLine`), or the whole file (neither). Requests it was asked for but didn't reach
     * (it stopped at a failure) lose their older results.
     */
    ran?: { atLine?: number; toLine?: number };
    /** The run was stopped by the person before it ended: it has no results, and no failure. */
    cancelled?: boolean;
    /** Set for results a run outside the editor (a terminal, a script) left in `.hurl/cache/`. */
    outside?: boolean;
}



export interface RunOptions {
    /** 1-based line: run only the entry there. */
    atLine?: number;
    /** 1-based line: run every entry up to the one there. */
    toLine?: number;
    profile?: string;
    /**
     * The folder that the files of one run of a folder or project share ({@link WholeRun}).
     * Without it, the run continues from the saved captures and cookies.
     */
    whole?: string;
}

/**
 * A run of a folder or a whole project, whose files run one by one. It starts without the
 * captured values and cookies that earlier runs saved, as `hurl-tools run` and CI do, so it
 * passes or fails the same every time. Its files pass their values on through a private folder.
 */
export class WholeRun implements vscode.Disposable {
    readonly dir = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-run-'));

    dispose(): void {
        try {
            fs.rmSync(this.dir, { recursive: true, force: true });
        } catch {
            // Windows, while something still reads it: the system clears its temp folder.
        }
    }
}

/** Extra environment for a project's runs (its secrets); set once by the extension. */
let envProvider: (root: string) => Promise<Record<string, string>> = async () => ({});

export function setRunEnvironment(provider: (root: string) => Promise<Record<string, string>>): void {
    envProvider = provider;
}

/** Where secrets that hooks set (`secrets.set()`) are kept; set once by the extension. */
let secretSaver: (root: string, name: string, value: string) => Promise<void> = async () => undefined;

export function setSecretSaver(saver: (root: string, name: string, value: string) => Promise<void>): void {
    secretSaver = saver;
}

/** Saves the secrets a run's hooks wrote to `file` (one JSON object per line), then removes it. */
export async function saveHookSecrets(root: string, file: string): Promise<string[]> {
    let text: string;
    try {
        text = fs.readFileSync(file, 'utf8');
        fs.rmSync(file, { force: true });
    } catch {
        return [];
    }
    const saved: string[] = [];
    for (const line of text.split('\n').filter((l) => l.trim())) {
        try {
            const { name, value } = JSON.parse(line) as { name: string; value: string };
            await secretSaver(root, name, value);
            saved.push(name);
        } catch {
            // A torn line: the hook's log already said what it tried.
        }
    }
    return saved;
}

let authPrompt: (root: string, message: string) => void = () => undefined;

/** Called after a run that stopped because its OAuth 2 flow needs a person to sign in. */
export function setAuthPrompt(prompt: (root: string, message: string) => void): void {
    authPrompt = prompt;
}

/** The "not signed in" error of a run's stderr, if that is why it stopped. */
export function authSignInNeeded(stderr: string): string | undefined {
    const m = /auth: (not signed in[^\n]*?)\. Sign in/.exec(stderr);
    return m ? `Hurl: ${m[1]}.` : undefined;
}

/** `HURL_TOOLS_LOG` from the `hurl.logLevel` setting, for every hurl-tools process. */
export function logEnv(): Record<string, string> {
    const level = vscode.workspace.getConfiguration('hurl').get<string>('logLevel', 'warn');
    return { HURL_TOOLS_LOG: level };
}

/** Process environment for running Hurl in the project at `root`. */
export async function runEnvironment(root: string): Promise<NodeJS.ProcessEnv> {
    return { ...process.env, ...proxyEnv(), ...logEnv(), ...(await envProvider(root)) };
}

/** At most this much of a run's stderr is kept (a hook can log megabytes). */
const STDERR_LIMIT = 4 * 1024 * 1024;

/** The text of the last `limit` bytes of `buf`. */
function tail(buf: Buffer, limit: number): string {
    return buf.length > limit ? '…\n' + buf.subarray(buf.length - limit).toString('utf8') : buf.toString('utf8');
}

/** Runs `hurl-tools run --json` on `file` and parses its result document. */
export async function runHurl(
    tool: ToolCommand,
    file: string,
    options: RunOptions,
    token?: vscode.CancellationToken
): Promise<RunResult> {
    if (!(await ensureTrusted())) {
        return { file, exitCode: 1, files: [], stderr: RESTRICTED_MESSAGE, finishedAt: new Date() };
    }
    if (token?.isCancellationRequested) {
        return { file, exitCode: 1, files: [], stderr: '', finishedAt: new Date(), cancelled: true };
    }
    const ran = { atLine: options.atLine, toLine: options.atLine === undefined ? options.toLine : undefined };
    const args = [...tool.args, '--json', '--cache-captures', '--no-color'];
    if (options.profile) {
        args.push('--profile', options.profile);
    }
    if (options.atLine !== undefined) {
        args.push('--at-line', String(options.atLine));
    } else if (options.toLine !== undefined) {
        args.push('--to-line', String(options.toLine));
    }
    args.push(file);

    const cwd = projectRoot(file);
    const done = editorRunStarted(cwd);
    const secretsOut = path.join(os.tmpdir(), `hurl-secrets-${process.pid}-${Date.now()}-${Math.random().toString(36).slice(2)}.jsonl`);
    const env = {
        ...(await runEnvironment(cwd)),
        HURL_TOOLS_SECRETS_OUT: secretsOut,
        ...(options.whole && { HURL_TOOLS_WHOLE_RUN: options.whole })
    };
    return new Promise((resolve, reject) => {
        const child = spawn(tool.command, args, { cwd, env });
        const out: Buffer[] = [];
        const err: Buffer[] = [];
        child.stdout.on('data', (d: Buffer) => out.push(d));
        child.stderr.on('data', (d: Buffer) => err.push(d));
        const sub = token?.onCancellationRequested(() => child.kill());
        child.on('error', (e) => {
            sub?.dispose();
            done();
            reject(e);
        });
        child.on('close', async (code) => {
            sub?.dispose();
            done();
            // Whatever happens here, the run must settle: a throw in this handler (a
            // result too large for one string) would leave the run spinning forever.
            try {
                await saveHookSecrets(cwd, secretsOut);
                const stderr = tail(Buffer.concat(err), STDERR_LIMIT);
                const signIn = authSignInNeeded(stderr);
                if (signIn) {
                    authPrompt(cwd, signIn);
                }
                let doc: { exitCode?: number; files?: HurlFileResult[] } = {};
                let note = '';
                try {
                    const stdout = Buffer.concat(out);
                    // The document is the last line; anything before it is not ours.
                    const start = stdout.lastIndexOf(0x0a, stdout.length - 2) + 1;
                    const lastLine = stdout.subarray(start).toString('utf8').trim();
                    doc = (lastLine ? parseJson(lastLine) : {}) as typeof doc;
                } catch (e) {
                    // Not JSON (an old binary, or a crash), or too large to read.
                    if (e instanceof RangeError) {
                        note = `\nerror: the run's results are too large to show (${e.message}).`;
                    }
                }
                for (const f of doc.files ?? []) {
                    if (f.log?.steps) {
                        buildLog(path.resolve(cwd, f.filename), cwd, f.log, f.entries);
                    }
                    f.entries = settleRetries(f.entries, textOnDisk(path.resolve(cwd, f.filename)));
                }
                resolve({
                    file,
                    exitCode: doc.exitCode ?? code ?? 1,
                    files: doc.files ?? [],
                    stderr: stderr + note,
                    finishedAt: new Date(),
                    ran,
                    // It may have ended just before the stop reached it.
                    ...(token?.isCancellationRequested && !doc.files ? { cancelled: true } : {})
                });
            } catch (e) {
                reject(e);
            }
        });
    });
}

function textOnDisk(file: string): string | undefined {
    try {
        return fs.readFileSync(file, 'utf8');
    } catch {
        return undefined;
    }
}

/** Editor runs per project folder: how many are running, and when recent ones ran. */
const editorRuns = new Map<string, { active: number; spans: [number, number][] }>();

/** Notes an editor run in `root`; call what it returns when the run ends. */
function editorRunStarted(root: string): () => void {
    const key = path.resolve(root);
    const s = editorRuns.get(key) ?? { active: 0, spans: [] };
    s.active++;
    editorRuns.set(key, s);
    const start = Date.now();
    let ended = false;
    return () => {
        if (!ended) {
            ended = true;
            s.active--;
            s.spans = [...s.spans.slice(-19), [start, Date.now()]];
        }
    };
}

/**
 * Whether `root`'s `.hurl/cache/` file written at `mtimeMs` may be the editor's own run's:
 * one is running there, or was while it was written. Those results come from the run
 * itself, not from the cache. A run writes its cache before its process exits, so the
 * span ends at the exit exactly: a terminal run started right after still counts.
 */
export function editorRunWrote(root: string, mtimeMs: number): boolean {
    const s = editorRuns.get(path.resolve(root));
    return !!s && (s.active > 0 || s.spans.some(([a, b]) => mtimeMs >= a - 100 && mtimeMs <= b));
}

/** Where the requests of `file` with results went after an edit, by their 1-based lines. */
export interface ResultsMoved { file: string; lines: Map<number, number> }

/** Latest result per entry, keyed by file path and 1-based request line. */
export class ResultStore {
    private readonly byFile = new Map<string, Map<number, HurlEntryResult>>();
    /** The text that the lines in `byFile` are of. */
    private readonly texts = new Map<string, string>();
    /** What was sent for each result, as it was written then. */
    private readonly sent = new WeakMap<HurlEntryResult['calls'], string>();
    private readonly movedEmitter = new vscode.EventEmitter<ResultsMoved>();
    /** Fires when edits moved requests that have results, before onDidChange. */
    readonly onDidMove = this.movedEmitter.event;
    private readonly emitter = new vscode.EventEmitter<string>();
    /** Fires with the file path whose results changed. */
    readonly onDidChange = this.emitter.event;
    private lastRun: RunResult | undefined;
    private readonly recorded = new vscode.EventEmitter<RunResult>();
    /** Fires with every recorded run, newest last. */
    readonly onDidRecord = this.recorded.event;
    record(result: RunResult): void {
        if (result.cancelled) {
            return;
        }
        if (!result.outside) {
            this.lastRun = result;
        }
        this.recorded.fire(result);
        for (const f of result.files) {
            const key = path.resolve(path.dirname(result.file), f.filename);
            // The run read the file on disk; an editor may have newer text already.
            let text: string | undefined;
            try {
                text = fs.readFileSync(key, 'utf8');
            } catch {
                // Gone since: its lines stay as they were.
            }
            if (text !== undefined) {
                this.follow(key, text);
                for (const e of f.entries) {
                    this.sent.set(e.calls, requestText(text, e.line) ?? '');
                }
            }
            const entries = this.byFile.get(key) ?? new Map<number, HurlEntryResult>();
            applyRun(entries, result, f.entries);
            this.byFile.set(key, entries);
            this.emitter.fire(key);
            const open = vscode.workspace.textDocuments.find((d) => d.uri.scheme === 'file' && path.resolve(d.uri.fsPath) === key);
            if (open?.isDirty) {
                this.follow(key, open.getText());
            }
        }
        if (result.files.length === 0) {
            this.emitter.fire(result.file);
        }
    }

    /** Keeps results on their requests when the text of `file` becomes `text`. */
    follow(file: string, text: string): void {
        const key = path.resolve(file);
        const entries = this.byFile.get(key);
        const before = this.texts.get(key);
        this.texts.set(key, text);
        if (!entries?.size || before === undefined || before === text) {
            return;
        }
        const to = followRequests(before, text);
        if ([...entries.keys()].every((l) => to.get(l) === l)) {
            return;
        }
        const moved = [...entries.values()].flatMap((r) => {
            const line = to.get(r.line);
            return line === undefined ? [] : [movedResult(r, line)];
        });
        entries.clear();
        moved.forEach((r) => entries.set(r.line, r));
        this.movedEmitter.fire({ file: key, lines: to });
        this.emitter.fire(key);
    }

    /** Follows edits in every editor. */
    watchEdits(): vscode.Disposable {
        return vscode.workspace.onDidChangeTextDocument((e) => {
            if (e.contentChanges.length && e.document.uri.scheme === 'file' && this.byFile.has(path.resolve(e.document.uri.fsPath))) {
                this.follow(e.document.uri.fsPath, e.document.getText());
            }
        });
    }

    /** Whether the request at `line1` was edited since it was sent. */
    edited(file: string, line1: number): boolean {
        const r = this.get(file, line1);
        const text = this.texts.get(path.resolve(file));
        return !!r && text !== undefined && this.sent.get(r.calls) !== requestText(text, line1);
    }

    /**
     * Shows what runs outside the editor (`hurl-tools run` in a terminal, a script) leave in
     * `.hurl/cache/`, so the gutter, response viewer and Test Explorer don't keep an older
     * result. The editor's own runs are recorded from their output instead.
     */
    watchCache(): vscode.Disposable {
        const watcher = vscode.workspace.createFileSystemWatcher('**/.hurl/cache/**/*.hurl.json');
        const load = (uri: vscode.Uri, tries = 0) => {
            const at = cacheSource(uri.fsPath);
            if (!at) {
                return;
            }
            let data: unknown;
            try {
                if (editorRunWrote(at.root, fs.statSync(uri.fsPath).mtimeMs)) {
                    return;
                }
                data = JSON.parse(fs.readFileSync(uri.fsPath, 'utf8'));
            } catch {
                // Caught mid-write (the runner writes in place) or gone: the watcher
                // may not report the end of that write, so look again shortly.
                if (tries < 5) {
                    setTimeout(() => load(uri, tries + 1), 200);
                }
                return;
            }
            try {
                this.record(cachedRun(at.source, data as Parameters<typeof cachedRun>[1]));
            } catch {
                // Not a results file.
            }
        };
        return vscode.Disposable.from(watcher, watcher.onDidChange(load), watcher.onDidCreate(load));
    }

    get(file: string, line1: number): HurlEntryResult | undefined {
        return this.byFile.get(path.resolve(file))?.get(line1);
    }

    forFile(file: string): Map<number, HurlEntryResult> | undefined {
        return this.byFile.get(path.resolve(file));
    }

    /** The latest run started from the editor. */
    get last(): RunResult | undefined {
        return this.lastRun;
    }

    dispose(): void {
        this.emitter.dispose();
        this.movedEmitter.dispose();
        this.recorded.dispose();
    }
}

/** First line of Hurl's error output for an entry, for short failure messages. */
export function firstError(stderr: string): string | undefined {
    const line = stderr.split('\n').map((l) => l.trim()).find((l) => l.startsWith('error:'));
    if (line === undefined) {
        return undefined;
    }
    // The cause ("URL rejected: Malformed input…") is on a detail line, not the title.
    return /URL rejected|Malformed input/i.test(stderr) ? explainError(`${line.replace(/^error:\s*/, '')}: URL rejected`) : line.replace(/^error:\s*/, '');
}

/**
 * The directory to run Hurl from: the nearest ancestor of `file` that holds a `.hurl/`
 * project folder, else the workspace folder, else the file's own directory. The runner
 * reads settings and writes its caches relative to it.
 */
export function projectRoot(file: string, exists: (p: string) => boolean = fs.existsSync): string {
    const folder = vscode.workspace.getWorkspaceFolder(vscode.Uri.file(file))?.uri.fsPath;
    let dir = path.dirname(file);
    for (;;) {
        // A file inside .hurl/ (a scratch file in .hurl/cache/) belongs to the project above
        // it, even when a run left a .hurl/cache/.hurl/ folder next to it.
        const inside = dir.split(/[\\/]/).includes('.hurl');
        if (!inside && exists(path.join(dir, '.hurl'))) {
            return dir;
        }
        const parent = path.dirname(dir);
        if (parent === dir || (folder && !parent.startsWith(folder))) {
            break;
        }
        dir = parent;
    }
    return folder ?? path.dirname(file);
}
