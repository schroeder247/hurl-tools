import * as assert from 'assert';
import * as http from 'http';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import { eventually } from './helpers';

/** End-to-end: real VS Code, the real hurl-tools binary, a local HTTP server. */
describe('Hurl extension', () => {
    let server: http.Server;
    let api: HurlExtensionApi;
    const fixture = path.resolve(__dirname, '../../src/itest/fixture/api.hurl');

    before(async () => {
        server = http.createServer((req, res) => {
            if (req.url === '/secret') {
                res.statusCode = req.headers['x-token'] === 's3cret' ? 200 : 401;
            }
            if (req.url === '/signed') {
                res.statusCode = req.headers['x-sig'] === 'signed' ? 200 : 401;
            }
            res.end('hi');
        });
        await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
        const port = (server.address() as { port: number }).port;

        // runTest.ts sets hurl.server.path in the test profile from HURL_TOOLS_PATH.
        // Pass {{host}} through Hurl's own HURL_VARIABLE_ environment variables.
        process.env.HURL_VARIABLE_host = `http://127.0.0.1:${port}`;

        const ext = vscode.extensions.getExtension('schroeder247.hurl')!;
        api = (await ext.activate()) as HurlExtensionApi;
        await vscode.window.showTextDocument(vscode.Uri.file(fixture));
    });

    after(() => server.close());

    it('registers its commands', async () => {
        const all = await vscode.commands.getCommands(true);
        for (const id of ['hurl.sendRequest', 'hurl.runToHere', 'hurl.showPipeline', 'hurl.openAsNotebook', 'hurl.response.addAssert', 'hurl.setSecret', 'hurl.initProject', 'hurl.gettingStarted']) {
            assert.ok(all.includes(id), `${id} is registered`);
        }
    });

    it('starts the language server and shows its diagnostics', async function () {
        this.timeout(30000);
        const file = vscode.Uri.file(path.resolve(__dirname, '../../src/itest/fixture/lsp/broken.hurl'));
        await vscode.window.showTextDocument(file);
        let messages: string[] = [];
        for (let i = 0; i < 100 && !messages.length; i++) {
            messages = vscode.languages.getDiagnostics(file).map((d) => d.message);
            await new Promise((r) => setTimeout(r, 200));
        }
        assert.ok(messages.some((m) => m.includes('missing.js')), `diagnostics: ${JSON.stringify(messages)}`);
    });

    it('shows CodeLens above each request', async () => {
        const lenses = await vscode.commands.executeCommand<vscode.CodeLens[]>('vscode.executeCodeLensProvider', vscode.Uri.file(fixture));
        const sends = lenses.filter((l) => l.command?.command === 'hurl.sendRequest');
        assert.strictEqual(sends.length, 2);
    });

    it('passes keychain secrets to Hurl and redacts them', async () => {
        const file = path.resolve(__dirname, '../../src/itest/fixture/secret.hurl');
        await api.setSecret(file, 'token', 's3cret');
        await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(file), 1);
        const call = api.lastRun()!.files[0]?.entries[0]?.calls[0];
        assert.strictEqual(call?.response.status, 200, api.lastRun()!.stderr);
        const header = call!.request.headers.find((h) => h.name === 'X-Token');
        assert.strictEqual(header?.value, '***');
    });

    it('runs a JavaScript before hook on V8 and uses the variable it sets', async () => {
        const file = path.resolve(__dirname, '../../src/itest/fixture/hooked/hooks.hurl');
        await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(file), 2);
        const run = api.lastRun()!;
        const call = run.files[0]?.entries[0]?.calls[0];
        assert.strictEqual(call?.response.status, 200, run.stderr);
    });

    it('sends a request and records the response', async () => {
        await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(fixture), 1);
        const run = api.lastRun();
        assert.ok(run, 'a run was recorded');
        const entry = run!.files[0]?.entries[0];
        assert.strictEqual(entry?.calls[0].response.status, 200, run!.stderr);
        assert.strictEqual(entry?.calls[0].response.bodyText, 'hi');
        assert.deepStrictEqual(entry?.captures, [{ name: 'greeting', value: 'hi' }]);
    });

    it('runs a whole file in the editor, recording every request', async () => {
        await vscode.commands.executeCommand('hurl.runFile', vscode.Uri.file(fixture));
        const entries = api.lastRun()!.files[0].entries;
        assert.deepStrictEqual(entries.map((e) => e.line), [1, 8]);
        assert.ok(entries.every((e) => e.calls[0]?.response.status === 200));
    });

    it('puts failed asserts and run errors in the Problems panel', async function () {
        this.timeout(30000);
        const failing = vscode.Uri.file(path.resolve(__dirname, '../../src/itest/fixture/failing.hurl'));
        await vscode.commands.executeCommand('hurl.runFile', failing);
        const problems = await eventually('run problems', () => {
            const d = vscode.languages.getDiagnostics(failing).filter((x) => x.source === 'hurl' && x.code === 'run');
            return d.length ? d : undefined;
        });
        assert.strictEqual(problems[0].range.start.line, 3, JSON.stringify(problems.map((p) => [p.range.start.line, p.message])));
        assert.match(problems[0].message, /hi/);
    });

    it('lists commands under Hurl in the Command Palette, with the views registered', async () => {
        const all = await vscode.commands.getCommands(true);
        for (const id of ['hurl.showLog', 'hurl.refreshRequests', 'hurl.requests.focus']) {
            assert.ok(all.includes(id), `${id} is registered`);
        }
        await vscode.commands.executeCommand('hurl.requests.focus');
        await vscode.commands.executeCommand('hurl.showLog');
    });

    it('runs to a later entry with captures flowing in', async () => {
        await vscode.commands.executeCommand('hurl.runToHere', vscode.Uri.file(fixture), 8);
        const entries = api.lastRun()!.files[0].entries;
        assert.deepStrictEqual(entries.map((e) => e.line), [1, 8]);
        assert.ok(entries[1].calls[0].request.url.endsWith('again=hi'));
    });

    it('opens a .hurl file as a notebook with one cell per request', async () => {
        await vscode.commands.executeCommand('hurl.openAsNotebook', vscode.Uri.file(fixture));
        const nb = vscode.window.activeNotebookEditor?.notebook;
        assert.strictEqual(nb?.notebookType, 'hurl-notebook');
        assert.strictEqual(nb?.cellCount, 2);
    });

    it('runs notebook cells and shows the response', async function () {
        this.timeout(60000);
        const nb = vscode.window.activeNotebookEditor!.notebook;
        await vscode.commands.executeCommand('notebook.selectKernel', { id: 'hurl-notebook-runner', extension: 'schroeder247.hurl' });
        await vscode.commands.executeCommand('notebook.execute', nb.uri);
        const text = (i: number) =>
            nb.cellAt(i).outputs.flatMap((o) => o.items.map((it) => Buffer.from(it.data).toString('utf8'))).join('\n');
        await eventually('both cells to finish', () =>
            nb.cellAt(0).executionSummary?.success !== undefined && nb.cellAt(1).executionSummary?.success !== undefined ? true : undefined
        );
        assert.match(text(0), /\*\*200\*\*/, text(0));
        assert.match(text(0), /hi/);
        // The second cell uses the first cell's capture.
        assert.strictEqual(nb.cellAt(1).executionSummary?.success, true, text(1));
        await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
    });

    it('sends requests through VS Code\'s http.proxy, except for http.noProxy hosts', async function () {
        this.timeout(60000);
        const seen: string[] = [];
        const proxy = http.createServer((req, res) => {
            seen.push(req.url ?? '');
            res.end('via-proxy');
        });
        await new Promise<void>((r) => proxy.listen(0, '127.0.0.1', r));
        const http_ = vscode.workspace.getConfiguration('http');
        try {
            await http_.update('proxy', `http://127.0.0.1:${(proxy.address() as { port: number }).port}`, vscode.ConfigurationTarget.Global);
            const viaProxy = path.resolve(__dirname, '../../src/itest/fixture/proxy.hurl');
            await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(viaProxy), 1);
            let run = api.lastRun()!;
            assert.strictEqual(run.files[0]?.entries[0]?.calls[0]?.response.bodyText, 'via-proxy', run.stderr);
            assert.deepStrictEqual(seen, ['http://hurl-proxy.test/ping']);

            await http_.update('noProxy', ['127.0.0.1'], vscode.ConfigurationTarget.Global);
            await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(fixture), 1);
            run = api.lastRun()!;
            assert.strictEqual(run.files[0]?.entries[0]?.calls[0]?.response.bodyText, 'hi', run.stderr);
            assert.strictEqual(seen.length, 1, `the proxy saw ${JSON.stringify(seen)}`);
        } finally {
            await http_.update('proxy', undefined, vscode.ConfigurationTarget.Global);
            await http_.update('noProxy', undefined, vscode.ConfigurationTarget.Global);
            proxy.close();
        }
    });

    /** Debugs `hurlFile` and checks that a breakpoint at 0-based `line` of `scriptName` stops there; returns the paused frame's value of `expr`. */
    const breakInHook = async (hurlFile: string, scriptName: string, line: number, expr?: string): Promise<string | undefined> => {
        const file = path.resolve(__dirname, '../../src/itest/fixture/hooked', hurlFile);
        const script = path.resolve(__dirname, '../../src/itest/fixture/hooked/.hurl/scripts', scriptName);
        vscode.debug.addBreakpoints([
            new vscode.SourceBreakpoint(new vscode.Location(vscode.Uri.file(script), new vscode.Position(line, 0)))
        ]);
        let value: string | undefined;

        // A log of every debug adapter message, printed if a stage times out.
        const log: string[] = [];
        const note = (s: string) => log.push(`${new Date().toISOString()} ${s}`.slice(0, 600));
        const stage = <T>(name: string, p: PromiseLike<T>, ms = 30000) =>
            Promise.race([
                Promise.resolve(p),
                new Promise<T>((_, reject) =>
                    setTimeout(() => reject(new Error(`timed out waiting for: ${name}\n${log.join('\n')}`)), ms)
                )
            ]);

        // The Hurl session stops on entry; the JavaScript debugger's session stops at the
        // breakpoint in the hook.
        let onHurlStop: (s: vscode.DebugSession) => void = () => undefined;
        let onScriptStop: (s: vscode.DebugSession, threadId: number) => void = () => undefined;
        const hurlStopped = new Promise<vscode.DebugSession>((r) => (onHurlStop = r));
        const scriptStopped = new Promise<[vscode.DebugSession, number]>((r) => (onScriptStop = (s, t) => r([s, t])));
        const tracker = vscode.debug.registerDebugAdapterTrackerFactory('*', {
            createDebugAdapterTracker: (session) => {
                note(`session ${session.type} "${session.name}" started`);
                return {
                    onWillReceiveMessage: (m: unknown) => note(`${session.type} <- ${JSON.stringify(m)}`),
                    onDidSendMessage: (m: { type?: string; event?: string; body?: { threadId?: number } }) => {
                        note(`${session.type} -> ${JSON.stringify(m)}`);
                        if (m.type === 'event' && m.event === 'stopped') {
                            if (session.type === 'hurl') {
                                onHurlStop(session);
                            } else {
                                onScriptStop(session, m.body?.threadId ?? 0);
                            }
                        }
                    },
                    onError: (e: Error) => note(`${session.type} error ${e.message}`),
                    onExit: (code: number | undefined) => note(`${session.type} exited ${code}`)
                };
            }
        });
        try {
            assert.ok(await vscode.debug.startDebugging(undefined, { type: 'hurl', request: 'launch', name: 'hook test', program: file, stopOnEntry: true }));
            const hurl = await stage('the Hurl session to stop on entry', hurlStopped);
            const stepped = hurl.customRequest('next', { threadId: 1 });

            const [js, threadId] = await stage('the JavaScript debugger to stop in the hook', scriptStopped, 60000);
            const trace = await js.customRequest('stackTrace', { threadId });
            const top = trace.stackFrames[0];
            assert.ok(String(top.source?.path).endsWith(scriptName), JSON.stringify(top.source));
            assert.strictEqual(top.line, line + 1);
            if (expr) {
                // Step over the line, then read a value the script just computed.
                await js.customRequest('next', { threadId });
                await new Promise((r) => setTimeout(r, 500));
                const frames = await js.customRequest('stackTrace', { threadId });
                value = (await js.customRequest('evaluate', { expression: expr, frameId: frames.stackFrames[0].id, context: 'watch' })).result;
            }
            try {
                await js.customRequest('continue', { threadId });
            } catch (e) {
                throw new Error(`continue failed: ${e}\n${log.join('\n')}`, { cause: e });
            }
            await stage('the step over the request to finish', stepped);
        } finally {
            tracker.dispose();
            vscode.debug.removeBreakpoints(vscode.debug.breakpoints);
            await Promise.resolve(vscode.debug.stopDebugging()).catch((e) => note(`stopDebugging: ${e}`));
        }
        return value;
    };

    it('stops at a breakpoint in a JavaScript hook while debugging', async function () {
        this.timeout(120000);
        await breakInHook('hooks.hurl', 'sign.js', 1);
    });

    it('stops at a breakpoint in a plain script, on the script\'s own line', async function () {
        this.timeout(120000);
        assert.strictEqual(await breakInHook('plain.hurl', 'stamp.js', 1, 'sig'), "'plain-GET'");
    });
});
