import * as assert from 'assert';
import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as http from 'http';
import * as path from 'path';
import * as vscode from 'vscode';

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Saves a screenshot when HURL_ITEST_SHOTS names a folder. */
function shot(name: string): void {
    const dir = process.env.HURL_ITEST_SHOTS;
    if (dir) {
        fs.mkdirSync(dir, { recursive: true });
        execFileSync('import', ['-window', 'root', path.join(dir, `${name}.png`)]);
    }
}

/** The order API of orders.hurl: a new order is "pending", so the file's last check fails. */
function api(seen: string[]): http.Server {
    return http.createServer((req, res) => {
        seen.push(`${req.method} ${req.url}`);
        const send = (status: number, body: unknown) => {
            res.writeHead(status, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(body));
        };
        req.resume();
        if (req.url === '/login') {
            send(200, { token: 'demo-token', user: { id: 7, name: 'Ada' } });
        } else if (req.headers.authorization !== 'Bearer demo-token') {
            send(401, { error: 'not signed in' });
        } else if (req.method === 'POST') {
            send(201, { id: 'ord_1', trace: req.headers['x-trace'] ?? null });
        } else {
            send(200, { id: 'ord_1', status: 'pending', total: 42.5 });
        }
    });
}

describe('Debugging a file with hooks', function () {
    this.timeout(120000);

    interface Stop {
        session: vscode.DebugSession;
        reason: string;
        text?: string;
        threadId: number;
    }
    const seen: string[] = [];
    const server = api(seen);
    const stops: Stop[] = [];
    let taken = 0;
    const subs: vscode.Disposable[] = [];
    let file: vscode.Uri;
    let script: vscode.Uri;
    let doc: vscode.TextDocument;

    before(async () => {
        await vscode.extensions.getExtension('schroeder247.hurl')!.activate();
        const root = vscode.workspace.workspaceFolders![0].uri;
        file = vscode.Uri.joinPath(root, 'orders.hurl');
        script = vscode.Uri.joinPath(root, '.hurl/scripts/trace.js');
        await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
        fs.writeFileSync(path.join(root.fsPath, '.hurl/.env'), `host=http://127.0.0.1:${(server.address() as { port: number }).port}\n`);
        doc = await vscode.workspace.openTextDocument(file);
        await vscode.window.showTextDocument(doc);
        subs.push(
            vscode.debug.registerDebugAdapterTrackerFactory('*', {
                createDebugAdapterTracker: (session) => ({
                    onDidSendMessage: (m: { event?: string; body?: { reason: string; text?: string; threadId?: number } }) => {
                        if (m.event === 'stopped' && m.body) {
                            stops.push({ session, reason: m.body.reason, text: m.body.text, threadId: m.body.threadId ?? 1 });
                        }
                    }
                })
            })
        );
    });

    afterEach(async () => {
        vscode.debug.removeBreakpoints(vscode.debug.breakpoints);
        await vscode.debug.stopDebugging();
        await sessionEnd();
    });

    after(() => {
        subs.forEach((s) => s.dispose());
        server.close();
    });

    const line = (start: string, nth = 0) =>
        doc.getText().split('\n').map((l, i) => (l.startsWith(start) ? i : -1)).filter((i) => i >= 0)[nth];
    const breakAt = (uri: vscode.Uri, at: number) =>
        vscode.debug.addBreakpoints([new vscode.SourceBreakpoint(new vscode.Location(uri, new vscode.Position(at, 0)))]);

    /** The next stop of any session, in order. */
    async function nextStop(what: string): Promise<Stop> {
        for (let i = 0; i < 300 && stops.length <= taken; i++) {
            await sleep(100);
        }
        assert.ok(stops.length > taken, `timed out waiting for: ${what}`);
        const stop = stops[taken++];
        await sleep(300); // VS Code reads the stack before commands act on it.
        return stop;
    }

    async function sessionEnd(): Promise<void> {
        for (let i = 0; i < 100 && vscode.debug.activeDebugSession; i++) {
            await sleep(100);
        }
        assert.strictEqual(vscode.debug.activeDebugSession, undefined, 'the session ended');
    }

    async function start(): Promise<void> {
        seen.length = 0;
        taken = stops.length;
        assert.ok(
            await vscode.debug.startDebugging(vscode.workspace.workspaceFolders![0], {
                type: 'hurl', request: 'launch', name: 'orders', program: file.fsPath
            })
        );
    }

    it('shows project variables beside captures, and pauses on a failed assert', async () => {
        breakAt(file, line('POST', 1));
        await start();
        const { session } = await nextStop('the breakpoint on create');
        const scopes: { name: string; variablesReference: number }[] = (await session.customRequest('scopes', { frameId: 1 })).scopes;
        const names = async (scope: string) => {
            const variablesReference = scopes.find((s) => s.name === scope)!.variablesReference;
            const { variables } = await session.customRequest('variables', { variablesReference });
            return variables.map((v: { name: string }) => v.name);
        };
        assert.deepStrictEqual(await names('Captured Variables'), ['token', 'user_id']);
        assert.ok((await names('Project Variables')).includes('host'));
        const url = await session.customRequest('evaluate', { expression: '{{host}}/users/{{user_id}}', context: 'watch' });
        assert.match(url.result, /^http:\/\/127\.0\.0\.1:\d+\/users\/7$/);

        void vscode.commands.executeCommand('workbench.action.debug.continue');
        const failed = await nextStop('the failed check');
        assert.strictEqual(failed.reason, 'exception');
        assert.match(failed.text ?? '', /actual string <pending>, expected string <shipped>/);
        assert.strictEqual(vscode.window.activeTextEditor?.selection.active.line, line('GET', 0));
        await sleep(700);
        shot('debug-failed-assert');
        void vscode.commands.executeCommand('workbench.action.debug.continue');
        await sessionEnd();
        assert.deepStrictEqual(seen, ['POST /login', 'POST /orders', 'GET /orders/ord_1'], 'the request after the failure is not sent');
    });

    it('restarts and stops while paused inside a hook', async () => {
        breakAt(script, 1);
        await start();
        assert.strictEqual((await nextStop('the breakpoint in the hook')).session.type, 'pwa-node');
        shot('debug-in-hook');
        await vscode.commands.executeCommand('workbench.action.debug.restart');
        assert.strictEqual((await nextStop('the hook again, after Restart')).session.type, 'pwa-node');
        assert.deepStrictEqual(seen, ['POST /login', 'POST /login'], 'the file ran again from the top');
        await vscode.commands.executeCommand('workbench.action.debug.stop');
        await sessionEnd();
        assert.strictEqual(seen.length, 2, 'nothing was sent after Stop');
    });

    it('stops after Restart on a request', async () => {
        breakAt(file, line('POST', 0));
        await start();
        await nextStop('the breakpoint on login');
        await vscode.commands.executeCommand('workbench.action.debug.restart');
        await nextStop('the breakpoint on login again');
        await vscode.commands.executeCommand('workbench.action.debug.stop');
        await sessionEnd();
        assert.deepStrictEqual(seen, []);
    });

    /** The top stack frame, once the step that was just asked for has stopped. */
    async function top(what: string): Promise<{ id: number; name: string; line: number; column: number; endColumn?: number }> {
        const { session, threadId } = await nextStop(what);
        return (await session.customRequest('stackTrace', { threadId })).stackFrames[0];
    }

    async function stepIn(what: string) {
        void vscode.commands.executeCommand('workbench.action.debug.stepInto');
        return top(what);
    }

    /** Types into the Debug Console, as a person does. */
    async function typeInConsole(text: string): Promise<void> {
        await vscode.commands.executeCommand('workbench.debug.action.focusRepl');
        await sleep(300);
        await vscode.commands.executeCommand('type', { text });
        await sleep(300);
        await vscode.commands.executeCommand('hideSuggestWidget');
        await vscode.commands.executeCommand('repl.action.acceptInput');
        await sleep(700);
    }

    it('steps inside a request, from its hook to each filter', async () => {
        breakAt(file, line('GET', 0));
        await start();
        await nextStop('the breakpoint on check');
        const ready = await stepIn('ready to send');
        assert.strictEqual(ready.name, 'Ready to send');
        const session = vscode.debug.activeDebugSession!;
        const scopes: { name: string; variablesReference: number }[] = (await session.customRequest('scopes', { frameId: ready.id })).scopes;
        assert.ok(scopes.some((s) => s.name === 'Request'), JSON.stringify(scopes));
        await sleep(500);
        shot('debug-ready-to-send');
        const before = seen.length;
        const changed = await session.customRequest('setVariable', {
            variablesReference: scopes.find((s) => s.name === 'Request')!.variablesReference, name: 'url', value: '{{host}}/orders/other'
        });
        assert.match(changed.value, /\/orders\/other$/);
        assert.strictEqual(seen.length, before, 'it is not sent yet');
        assert.strictEqual((await stepIn('the response')).name, 'Response 200');
        assert.strictEqual(seen[seen.length - 1], 'GET /orders/other');
        assert.match((await stepIn('the assert')).name, /^Assert .*\(fails\)$/);
        const query = await stepIn('its query');
        assert.strictEqual(query.name, 'jsonpath "$.status"');
        const predicate = await stepIn('its predicate');
        assert.strictEqual(predicate.name, '== "shipped"');
        assert.strictEqual(vscode.window.activeTextEditor?.selection.active.line, line('jsonpath'));
        await sleep(700);
        shot('debug-filter-by-filter');
    });

    it('sends requests from the Debug Console and saves what worked', async () => {
        const original = fs.readFileSync(file.fsPath, 'utf8');
        try {
            breakAt(file, line('GET', 1));
            // Past the assert that fails: "check" is changed to what the API answers.
            fs.writeFileSync(file.fsPath, original.replace('"shipped"', '"pending"'));
            await sleep(500);
            await start();
            await nextStop('the breakpoint on after');
            await vscode.commands.executeCommand('workbench.action.closePanel');
            const before = seen.length;
            await typeInConsole('GET {{host}}/orders/ord_9\nAuthorization: Bearer {{token}}');
            assert.strictEqual(seen[seen.length - 1], 'GET /orders/ord_9');
            await typeInConsole('$.total > 40');
            await typeInConsole('save');
            await sleep(700);
            shot('debug-console-prompt');
            assert.strictEqual(seen.length, before + 1);
            // `save` keeps the file's own line ends, which are CRLF in a Windows checkout.
            const saved = fs.readFileSync(file.fsPath, 'utf8').replace(/\r\n/g, '\n');
            assert.ok(
                saved.includes(
                    'GET {{host}}/orders/ord_9\nAuthorization: Bearer {{token}}\nHTTP 200\n[Asserts]\njsonpath "$.total" > 40\n\n# @name after\n'
                ),
                saved
            );
            const { session, threadId } = stops[taken - 1];
            const [frame] = (await session.customRequest('stackTrace', { threadId })).stackFrames;
            assert.match(frame.name, /^Entry 5: /);
            assert.strictEqual(saved.split('\n')[frame.line - 1], 'GET {{host}}/orders/{{order_id}}');
        } finally {
            await vscode.debug.stopDebugging();
            await sessionEnd();
            fs.writeFileSync(file.fsPath, original);
            await sleep(500);
        }
    });

    it('stops at a breakpoint only when its condition holds', async () => {
        const at = (l: number, condition: string) =>
            new vscode.SourceBreakpoint(new vscode.Location(file, new vscode.Position(l, 0)), true, condition);
        vscode.debug.addBreakpoints([at(line('POST', 1), 'user_id == 8'), at(line('HTTP 200', 1), '$.total > 40')]);
        await start();
        assert.strictEqual((await top('the response of check')).name, 'Response 200');
        assert.deepStrictEqual(seen, ['POST /login', 'POST /orders', 'GET /orders/ord_1']);
    });
});
