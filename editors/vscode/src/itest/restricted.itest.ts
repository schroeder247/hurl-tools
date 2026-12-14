import * as assert from 'assert';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import { EchoServer, eventually, startEchoServer, within } from './helpers';

/**
 * An untrusted folder (Restricted Mode). Editing help keeps working; nothing that
 * sends requests or runs code does, and the folder's own `hurl.server.path` (which
 * would run any binary it names) is ignored.
 */
describe('Hurl in Restricted Mode', () => {
    const root = path.resolve(__dirname, '../../src/itest/restricted');
    const file = vscode.Uri.file(path.join(root, 'api.hurl'));
    let server: EchoServer;
    let api: HurlExtensionApi;

    before(async () => {
        server = await startEchoServer();
        process.env.HURL_VARIABLE_host = server.url;
        api = (await vscode.extensions.getExtension('schroeder247.hurl')!.activate()) as HurlExtensionApi;
        await vscode.window.showTextDocument(file);
    });

    after(() => server.close());

    it('opens the folder untrusted', () => {
        assert.strictEqual(vscode.workspace.isTrusted, false);
    });

    it('keeps language server diagnostics, ignoring the folder\'s server path', async function () {
        this.timeout(60000);
        const broken = vscode.Uri.file(path.join(root, 'broken.hurl'));
        await vscode.window.showTextDocument(broken);
        await eventually('diagnostics', () =>
            vscode.languages.getDiagnostics(broken).some((d) => d.message.includes('missing-in-restricted.js')) ? true : undefined
        );
    });

    it('keeps CodeLens', async () => {
        const lenses = await vscode.commands.executeCommand<vscode.CodeLens[]>('vscode.executeCodeLensProvider', file);
        assert.ok(lenses.length > 0);
    });

    it('does not send requests', async () => {
        await vscode.commands.executeCommand('hurl.sendRequest', file, 1);
        await new Promise((r) => setTimeout(r, 1000));
        assert.deepStrictEqual(server.hits, []);
        const run = api.lastRun();
        if (run) {
            assert.match(run.stderr, /Restricted Mode/);
        }
    });

    it('does not run notebook cells', async () => {
        await vscode.commands.executeCommand('hurl.openAsNotebook', file);
        const nb = vscode.window.activeNotebookEditor!.notebook;
        // VS Code may ask for trust here; a pending prompt counts as not running.
        await within(vscode.commands.executeCommand('notebook.selectKernel', { id: 'hurl-notebook-runner', extension: 'schroeder247.hurl' }), 5000, undefined);
        await within(vscode.commands.executeCommand('notebook.execute', nb.uri), 5000, undefined);
        await new Promise((r) => setTimeout(r, 2000));
        assert.deepStrictEqual(server.hits, []);
        await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
    });

    it('does not start the debugger', async () => {
        let started = false;
        try {
            // VS Code may ask for trust first; a pending prompt counts as not started.
            started = await within(vscode.debug.startDebugging(undefined, { type: 'hurl', request: 'launch', name: 'restricted', program: file.fsPath }), 5000, false);
        } catch {
            started = false;
        }
        await new Promise((r) => setTimeout(r, 1000));
        assert.strictEqual(started, false);
        assert.deepStrictEqual(server.hits, []);
        await vscode.debug.stopDebugging();
    });
});
