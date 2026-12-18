import * as assert from 'assert';
import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { mcpProvider } from '../mcp';
import { eventually, startEchoServer, within } from './helpers';

/**
 * The extension offers `hurl-tools mcp` to VS Code's agents. These tests start the server the way
 * VS Code does, call its tools through `vscode.lm`, and check the rules an agent run is held to.
 *
 * Set HURL_ITEST_SHOTS to a folder to save screenshots (X11, ImageMagick `import`).
 */
describe('AI agents (MCP)', function () {
    this.timeout(180000);

    const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
    const shot = async (name: string, settle = 1200) => {
        const dir = process.env.HURL_ITEST_SHOTS;
        if (!dir) {
            return;
        }
        await sleep(settle);
        fs.mkdirSync(dir, { recursive: true });
        try {
            execFileSync('import', ['-window', 'root', path.join(dir, `${name}.png`)]);
        } catch (err) {
            console.log(`screenshot ${name} failed: ${err}`);
        }
    };
    const vscodeExtension = () => {
        const extension = vscode.extensions.getExtension('schroeder247.hurl')!;
        return { extension, extensionPath: extension.extensionPath };
    };
    const root = () => vscode.workspace.workspaceFolders![0].uri.fsPath;
    const hurlTools = () => vscode.lm.tools.filter((t) => /^mcp_.*_hurl_/.test(t.name));
    const toolName = (short: string) => {
        const t = hurlTools().find((x) => x.name.endsWith(`_${short}`));
        assert.ok(t, `tool ${short} is listed`);
        return t!.name;
    };
    const call = async (short: string, input: object): Promise<{ text: string; json: any }> => {
        const r = await vscode.lm.invokeTool(toolName(short), { input, toolInvocationToken: undefined });
        const text = r.content
            .map((p) => (p instanceof vscode.LanguageModelTextPart ? p.value : ''))
            .join('');
        let json: any;
        try {
            json = JSON.parse(text);
        } catch {
            json = undefined;
        }
        return { text, json };
    };
    const show = async (title: string, text: string) => {
        await vscode.commands.executeCommand('workbench.action.closeAuxiliaryBar');
        const doc = await vscode.workspace.openTextDocument({ language: 'jsonc', content: `// ${title}\n${text}` });
        await vscode.window.showTextDocument(doc, { preview: false });
        // Agents get compact JSON; indent it for people reading the screenshot.
        await vscode.commands.executeCommand('editor.action.formatDocument');
        await vscode.commands.executeCommand('notifications.clearAll');
    };
    const startServers = async () => {
        for (let i = 0; i < 30 && hurlTools().length === 0; i++) {
            await vscode.commands.executeCommand('workbench.mcp.startServer', '*', {
                autoTrustChanges: true,
                waitForLiveTools: true,
            });
            await sleep(1000);
        }
    };

    let api: Awaited<ReturnType<typeof startEchoServer>>;

    before(async () => {
        api = await startEchoServer();
        // Point the project at a local server the test can watch.
        fs.writeFileSync(path.join(root(), '.hurl', '.env'), `host=${api.url}\n`);
        await vscode.extensions.getExtension('schroeder247.hurl')!.activate();
    });

    after(() => api?.close());

    it('offers the Hurl server to agents, with its tools', async () => {
        await startServers();
        const names = hurlTools()
            .map((t) => t.name.replace(/^mcp_.*?_hurl_/, 'hurl_'))
            .sort();
        assert.deepStrictEqual(names, [
            'hurl_auth',
            'hurl_check',
            'hurl_graph',
            'hurl_history',
            'hurl_last_result',
            'hurl_list_requests',
            'hurl_project',
            'hurl_reference',
            'hurl_run',
            'hurl_schema',
            'hurl_send',
            'hurl_sync',
        ]);
    });

    it('gives VS Code no secrets to save, only to a starting server', async () => {
        const provider = mcpProvider(vscodeExtension(), async () => ({ HURL_SECRET_token: 's3cret' }))!;
        const [server] = await provider.provideMcpServerDefinitions();
        // VS Code keeps these definitions in plain text in its workspace storage.
        assert.ok(!JSON.stringify(server).includes('s3cret'));
        const resolved = await provider.resolveMcpServerDefinition(server);
        assert.strictEqual(resolved.env.HURL_SECRET_token, 's3cret');
    });

    it('describes the project without showing secrets', async () => {
        const { json, text } = await call('hurl_project', {});
        assert.ok(json, text);
        const profiles = json.projects[0].profiles.map((p: { name: string }) => p.name);
        assert.ok(profiles.includes('dev') && profiles.includes('prod'), text);
        await show('hurl_project, as the agent sees it', text);
        await shot('01-project-tool');
    });

    it('lists and checks requests', async () => {
        const list = await call('hurl_list_requests', {});
        assert.match(list.text, /"name":"list"/);
        assert.match(list.text, /"name":"create"/);
        const check = await call('hurl_check', { file: 'users.hurl' });
        assert.ok(check.json, check.text);
    });

    it('runs a read-only request', async () => {
        api.hits.length = 0;
        const { json, text } = await call('hurl_run', { file: 'users.hurl', name: 'list' });
        assert.ok(json, text);
        assert.deepStrictEqual(api.hits, ['/users'], text);
        await show('hurl_run users.hurl list', text);
        await shot('02-run-tool');
    });

    it('follows the per-profile rule for requests that change data', async () => {
        api.hits.length = 0;
        const denied = await call('hurl_run', { file: 'users.hurl', name: 'create', profile: 'prod' });
        assert.match(denied.text, /not allowed|refused|deny/i, denied.text);
        assert.deepStrictEqual(api.hits, [], 'nothing reached the server');

        const allowed = await call('hurl_run', { file: 'users.hurl', name: 'create', profile: 'dev' });
        assert.ok(allowed.json, allowed.text);
        assert.ok((api.hits as string[]).includes('/users'), allowed.text);
    });

    it('keeps runs on the project hosts', async () => {
        api.hits.length = 0;
        const { text } = await call('hurl_run', {
            file: 'users.hurl',
            name: 'list',
            variables: { host: 'http://example.invalid:9' },
        });
        assert.match(text, /blockedByGate|not on this project's list|blocked/i, text);
        await show('hurl_run to a host outside the project', text);
        await shot('03-gate-blocked');
    });

    it('shows history and data flow to agents', async () => {
        await call('hurl_run', { file: 'users.hurl', name: 'list' });
        const history = await call('hurl_history', { file: 'users.hurl', compare: true, name: 'list' });
        assert.ok(history.json?.after?.status === 200, history.text);
        await show('hurl_history: what changed between the last two runs', history.text);
        await shot('06-history-compare');
        const graph = await call('hurl_graph', { file: 'users.hurl' });
        assert.ok(graph.json?.inputs?.some((i: { name: string }) => i.name === 'host'), graph.text);
        await show('hurl_graph users.hurl', graph.text);
        await shot('07-graph');
    });

    it('tells agents the request at the cursor and shows responses in the viewer', async () => {
        const doc = await vscode.workspace.openTextDocument(path.join(root(), 'users.hurl'));
        const editor = await vscode.window.showTextDocument(doc);
        const createLine = doc.getText().split('\n').findIndex((l) => l.startsWith('POST'));
        editor.selection = new vscode.Selection(createLine, 0, createLine, 0);
        const text = async (name: string, input: object) => {
            const r = await vscode.lm.invokeTool(name, { input, toolInvocationToken: undefined });
            return r.content.map((p) => (p instanceof vscode.LanguageModelTextPart ? p.value : '')).join('');
        };
        const current = JSON.parse(await text('hurl_currentRequest', {}));
        assert.strictEqual(current.name, 'create');
        assert.strictEqual(current.method, 'POST');
        assert.strictEqual(current.line, createLine + 1);
        const shown = await text('hurl_showResponse', { file: 'users.hurl', name: 'list' });
        assert.match(shown, /Opened the response of .*users\.hurl:2 \(HTTP 200\)/);
        await vscode.commands.executeCommand('notifications.clearAll');
        await shot('08-show-response-tool', 2500);
    });

    it('gives agents only the part of a response they ask for', async () => {
        const body = encodeURIComponent(JSON.stringify({ users: [{ name: 'ada', id: 1 }, { name: 'bob', id: 2 }], total: 2 }));
        const send = (extra: object) =>
            call('hurl_send', { text: `GET {{host}}/echo/${body}\nHTTP 200\n`, ...extra });
        const picked = await send({ select: '$.users[*].name' });
        assert.deepStrictEqual(picked.json?.entries?.[0]?.response?.selected, ['ada', 'bob'], picked.text);
        assert.ok(!picked.text.includes('\n'), 'compact JSON');
        const summary = await send({ detail: 'summary' });
        assert.strictEqual(summary.json?.entries?.[0]?.response, undefined, summary.text);
        const filtered = await call('hurl_list_requests', { filter: 'POST' });
        assert.strictEqual(filtered.json?.total, 1, filtered.text);
        await show('hurl_send with select: "$.users[*].name"', picked.text);
        await shot('09-select');
    });

    it('routes agent runs through a corporate proxy and keeps an audit log', async () => {
        const settingsPath = path.join(root(), '.hurl', 'settings.json');
        const original = fs.readFileSync(settingsPath, 'utf8');
        const settings = JSON.parse(original);
        // The echo server stands in for the corporate proxy: it records the absolute URL.
        settings.profiles.corp = {
            mcp: {
                mutating: 'deny',
                audit: true,
                routes: [{ hosts: '127.0.0.1', proxy: `http://agent:{{proxy_password}}@${api.url.replace('http://', '')}` }],
            },
        };
        fs.writeFileSync(settingsPath, JSON.stringify(settings, null, 2));
        fs.writeFileSync(path.join(root(), '.hurl', '.env.local'), 'proxy_password=hunter2\n');
        try {
            const dry = await call('hurl_run', { file: 'users.hurl', name: 'list', profile: 'corp', dryRun: true });
            const via = `proxy ${api.url.replace('http://', '')}`;
            assert.strictEqual(dry.json?.plan?.requests?.[0]?.route, via, dry.text);
            assert.ok(!dry.text.includes('hunter2'), dry.text);
            await show('hurl_run dryRun with profile corp: each request\'s route', dry.text);
            await shot('10-dry-run-route');

            api.hits.length = 0;
            const run = await call('hurl_run', { file: 'users.hurl', name: 'list', profile: 'corp' });
            assert.ok(run.json?.ok, run.text);
            assert.deepStrictEqual(api.hits, [`${api.url}/users`], 'the proxy got the absolute URL');
            const denied = await call('hurl_run', { file: 'users.hurl', name: 'create', profile: 'corp' });
            assert.match(denied.text, /deny/, denied.text);

            const auditPath = path.join(root(), '.hurl', 'cache', 'mcp-audit.jsonl');
            const lines = fs.readFileSync(auditPath, 'utf8').trim().split('\n').map((l) => JSON.parse(l));
            assert.deepStrictEqual(lines.map((l) => l.outcome), ['sent', 'denied']);
            assert.ok(!fs.readFileSync(auditPath, 'utf8').includes('hunter2'));
            const doc = await vscode.workspace.openTextDocument(auditPath);
            await vscode.window.showTextDocument(doc, { preview: false });
            await vscode.commands.executeCommand('workbench.action.closeAuxiliaryBar');
            await vscode.commands.executeCommand('editor.action.toggleWordWrap');
            await shot('11-audit-log');
        } finally {
            fs.writeFileSync(settingsPath, original);
            fs.rmSync(path.join(root(), '.hurl', '.env.local'), { force: true });
        }
    });

    it('shows the server in the MCP output', async () => {
        await vscode.commands.executeCommand('workbench.action.closeAllEditors');
        await vscode.commands.executeCommand('notifications.clearAll');
        // Extension servers are named "<extension id>/<label>".
        await vscode.commands.executeCommand('workbench.mcp.showOutput', 'schroeder247.hurl/Hurl');
        await shot('04-server-output', 2000);
    });

    it('asks the person before a change when the rule is confirm', async () => {
        api.hits.length = 0;
        // No profile: the default rule is "confirm", so VS Code shows the server's question.
        const pending = call('hurl_run', { file: 'users.hurl', name: 'create' });
        await shot('05-approval-prompt', 3000);
        const outcome = await within(pending, 5000, undefined);
        console.log('APPROVAL OUTCOME', outcome ? outcome.text.slice(0, 300) : 'still waiting');
        if (!outcome) {
            await vscode.commands.executeCommand('workbench.action.closeQuickOpen');
            await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
        }
        // Whatever the answer path, nothing was sent without a yes.
        assert.deepStrictEqual(api.hits, []);
    });

    it('stops offering the server when hurl.mcp.enabled is off', async () => {
        await vscode.workspace.getConfiguration('hurl').update('mcp.enabled', false, vscode.ConfigurationTarget.Global);
        try {
            await eventually('hurl tools to go away', () => (hurlTools().length === 0 ? true : undefined), 30000);
        } finally {
            await vscode.workspace.getConfiguration('hurl').update('mcp.enabled', undefined, vscode.ConfigurationTarget.Global);
        }
    });
});
