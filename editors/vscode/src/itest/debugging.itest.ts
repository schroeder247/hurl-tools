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
});
