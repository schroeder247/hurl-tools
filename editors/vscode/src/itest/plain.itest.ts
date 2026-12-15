import * as assert from 'assert';
import * as path from 'path';
import * as vscode from 'vscode';

/**
 * A project with no Hurl in it: installing the extension must change nothing there. It
 * does not start, and it leaves the project's own .env to other tools.
 */
describe('Hurl in a project without Hurl files', () => {
    const root = path.resolve(__dirname, '../../src/itest/plain');

    it('does not activate, even with the project\'s code and .env open', async () => {
        await vscode.window.showTextDocument(vscode.Uri.file(path.join(root, 'src/index.js')));
        const env = await vscode.workspace.openTextDocument(vscode.Uri.file(path.join(root, '.env')));
        await vscode.window.showTextDocument(env);
        await new Promise((r) => setTimeout(r, 3000));
        assert.strictEqual(vscode.extensions.getExtension('schroeder247.hurl')!.isActive, false, `activated with ${env.languageId} open`);
        assert.ok(!['hurl', 'hurl-env'].includes(env.languageId), env.languageId);
    });
});
