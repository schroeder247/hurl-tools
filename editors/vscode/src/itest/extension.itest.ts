import * as assert from 'assert';
import * as http from 'http';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';

/** End-to-end: real VS Code, the real hurl-tools binary, a local HTTP server. */
describe('Hurl extension', () => {
    let server: http.Server;
    let api: HurlExtensionApi;
    const fixture = path.resolve(__dirname, '../../src/itest/fixture/api.hurl');

    before(async () => {
        server = http.createServer((_req, res) => res.end('hi'));
        await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
        const port = (server.address() as { port: number }).port;

        const config = vscode.workspace.getConfiguration('hurl');
        if (process.env.HURL_TOOLS_PATH) {
            await config.update('server.path', process.env.HURL_TOOLS_PATH, vscode.ConfigurationTarget.Global);
        }
        // Pass {{host}} through Hurl's own HURL_VARIABLE_ environment variables.
        process.env.HURL_VARIABLE_host = `http://127.0.0.1:${port}`;

        const ext = vscode.extensions.getExtension('schroeder247.hurl')!;
        api = (await ext.activate()) as HurlExtensionApi;
        await vscode.window.showTextDocument(vscode.Uri.file(fixture));
    });

    after(() => server.close());

    it('registers its commands', async () => {
        const all = await vscode.commands.getCommands(true);
        for (const id of ['hurl.sendRequest', 'hurl.runToHere', 'hurl.showPipeline', 'hurl.openAsNotebook', 'hurl.response.addAssert']) {
            assert.ok(all.includes(id), `${id} is registered`);
        }
    });

    it('shows CodeLens above each request', async () => {
        const lenses = await vscode.commands.executeCommand<vscode.CodeLens[]>('vscode.executeCodeLensProvider', vscode.Uri.file(fixture));
        const sends = lenses.filter((l) => l.command?.command === 'hurl.sendRequest');
        assert.strictEqual(sends.length, 2);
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
});
