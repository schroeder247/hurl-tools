import * as assert from 'assert';
import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import type { Setting, SettingsState } from '../settingsModel';
import type { SettingsMessage } from '../settingsView';
import { eventually } from './helpers';

/**
 * The settings page on a project below a workspace level: that it says which value runs use,
 * and that each change lands in the file it is for and nowhere else.
 *
 * Set HURL_ITEST_SHOTS to a folder to save a screenshot at each checkpoint.
 */
describe('Settings page', function () {
    this.timeout(60000);
    let api: HurlExtensionApi;
    let original: string;
    const ws = () => vscode.workspace.workspaceFolders![0].uri.fsPath;
    const f = (...p: string[]) => path.join(ws(), ...p);
    const file = () => f('orders', '.hurl', 'settings.json');
    const above = () => f('.hurl', 'settings.json');
    const read = (name = file()) => fs.readFileSync(name, 'utf8').replace(/\r\n/g, '\n');
    const state = (): SettingsState => api.settings()!.state!;
    const setting = (key: string): Setting => state().settings.find((s) => s.key === key)!;
    const send = (m: SettingsMessage) => api.settings()!.send(m);
    const set = (key: string, value: unknown, place = '0:') => send({ type: 'set', key, place, value });
    /** The place the value in use comes from. */
    const from = (key: string) => setting(key).from === undefined ? 'default' : state().places[setting(key).from!].id;
    const shot = async (name: string) => {
        const dir = process.env.HURL_ITEST_SHOTS;
        if (dir) {
            await vscode.commands.executeCommand('notifications.clearAll');
            await new Promise((r) => setTimeout(r, 1200));
            fs.mkdirSync(dir, { recursive: true });
            execFileSync('import', ['-window', 'root', path.join(dir, `${name}.png`)]);
        }
    };
    /** Writes settings.json as another program would, and waits for the page to follow. */
    const rewrite = async (text: string, done: () => boolean) => {
        fs.writeFileSync(file(), text);
        await eventually('the page to follow the file', () => done() || undefined);
    };

    before(async () => {
        fs.writeFileSync(above(), '{ "http": { "location": true, "maxTime": 60 } }\n');
        api = await vscode.extensions.getExtension<HurlExtensionApi>('schroeder247.hurl')!.activate();
        await vscode.commands.executeCommand('workbench.action.closeAuxiliaryBar');
        await vscode.commands.executeCommand('notifications.clearAll');
        await vscode.window.showTextDocument(vscode.Uri.file(f('orders', 'list.hurl')));
        await vscode.commands.executeCommand('hurl.openSettings');
        await eventually('the settings', () => api.settings()?.state);
        original = read();
    });

    it('shows every setting with the value runs use and where it comes from', async () => {
        assert.strictEqual(state().root, f('orders'));
        assert.deepStrictEqual(state().tabs.map((i) => state().places[i].id), ['0:', '1:', '0:dev', '0:staging']);
        assert.deepStrictEqual([setting('http.location').value, from('http.location')], [true, '1:']);
        assert.deepStrictEqual([setting('run.retry').default, from('run.retry')], [0, 'default']);
        assert.ok(state().settings.length > 80, `${state().settings.length} settings`);
        await shot('vscode-01-page');
    });

    it('writes to the project, the level above or a profile, and keeps comments', async () => {
        await set('http.location', false);
        assert.deepStrictEqual([setting('http.location').value, from('http.location')], [false, '0:']);
        assert.match(read(), /\/\/ What every request here uses/);
        assert.match(read(above()), /"location": true/);
        await set('run.retry', 5, '0:dev');
        assert.match(read(), /"dev": \{[^}]*\}[^}]*"retry": 5/);
        assert.strictEqual(from('run.retry'), 'default', 'dev is not the profile in use');
        await send({ type: 'profile', name: 'dev' });
        assert.deepStrictEqual([setting('run.retry').value, from('run.retry')], [5, '0:dev']);
        await shot('vscode-02-profile');
        await set('http.maxTime', 90, '1:');
        assert.match(read(above()), /"maxTime": 90/);
        await send({ type: 'profile', name: '' });
        // Each change comes back, newest first.
        for (let i = 0; i < 3; i++) {
            await send({ type: 'undo' });
        }
        assert.strictEqual(read(), original);
        assert.strictEqual(read(above()), '{ "http": { "location": true, "maxTime": 60 } }\n');
    });

    it('refuses what a setting or a profile can\'t hold', async () => {
        for (const [key, value, place] of [
            ['run.retry', 'lots'], ['run.retry', 1.5], ['run.repeat', -5], ['http.location', 'true'], ['auth.method', 'magic'],
            ['http.headers', []], ['http.headers', [1]], ['auth.password', { secret: 'a b' }], ['auth.password', { secret: 'a', env: 'b' }],
            ['http.location', true, '0:dev'], ['http.location', true, '0:gone'], ['http.nope', 1], ['profiles', {}]
        ] as [string, unknown, string?][]) {
            await set(key, value, place);
            assert.strictEqual(read(), original, `${key} = ${JSON.stringify(value)} in ${place ?? 'the project'}`);
        }
    });

    it('never gets a secret that is written in the file', async () => {
        await rewrite('{ "auth": { "method": "basic", "username": "u", "password": "LEAK-pw" } }', () => setting('auth.method').value === 'basic');
        assert.strictEqual(setting('auth.password').hidden, true);
        assert.ok(!JSON.stringify(state()).includes('LEAK'));
        await set('auth.password', { secret: 'api_token' });
        assert.ok(!read().includes('LEAK'));
        assert.deepStrictEqual(setting('auth.password').value, { secret: 'api_token' });
        await rewrite(original, () => from('auth.method') === 'default');
    });

    it('leaves unsaved and broken files alone', async () => {
        const doc = await vscode.workspace.openTextDocument(file());
        const editor = await vscode.window.showTextDocument(doc, vscode.ViewColumn.Beside);
        await editor.edit((e) => e.insert(new vscode.Position(0, 0), '// mine\n'));
        await set('run.retry', 2);
        assert.strictEqual(read(), original);
        assert.ok(doc.isDirty && doc.getText().startsWith('// mine'));
        await vscode.commands.executeCommand('workbench.action.files.revert');
        await vscode.commands.executeCommand('workbench.action.closeActiveEditor');

        await rewrite('{ "http": { ', () => state().broken.length > 0);
        assert.deepStrictEqual(state().broken, ['orders/.hurl/settings.json']);
        await set('run.retry', 2);
        assert.strictEqual(read(), '{ "http": { ');
        await shot('vscode-03-broken');
        // The other level can still be changed.
        await set('http.maxTime', 61, '1:');
        assert.match(read(above()), /"maxTime": 61/);
        await rewrite(original, () => !state().broken.length);
    });

    it('takes a change back only while the file is as it left it', async () => {
        await set('run.retry', 2);
        const edited = read().replace('"EUR"', '"USD"');
        await rewrite(edited, () => true);
        // Undo says so in a message, which nobody answers here.
        void send({ type: 'undo' });
        await eventually('the change to be forgotten', () => state().lastChange === undefined || undefined);
        assert.strictEqual(read(), edited);
        await rewrite(original, () => from('run.retry') === 'default');
    });

    it('starts from "auth": "none", a missing file and an empty one', async () => {
        await rewrite('{ "auth": "none" }', () => setting('auth.method').value === 'none');
        await set('auth.username', 'ann');
        assert.deepStrictEqual(JSON.parse(read()), { auth: { username: 'ann' } });
        await rewrite('', () => from('auth.username') === 'default');
        await set('run.retry', 1);
        assert.deepStrictEqual(JSON.parse(read()), { run: { retry: 1 } });
        fs.rmSync(file());
        await eventually('the file to be gone', () => from('run.retry') === 'default' || undefined);
        await set('run.retry', 4);
        assert.deepStrictEqual(JSON.parse(read()), { run: { retry: 4 } });
        await send({ type: 'reset', key: 'run.retry', place: '0:' });
        assert.deepStrictEqual(JSON.parse(read()), {});
        await rewrite(original, () => state().profiles.length === 2);
    });

    it('goes to a setting that was just saved, while the editor still has the old text', async () => {
        await vscode.window.showTextDocument(await vscode.workspace.openTextDocument(file()), vscode.ViewColumn.Beside);
        await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
        await rewrite('', () => state().profiles.length === 0);
        await set('run.retry', 3);
        await set('variables.requiredSecrets', ['one']);
        await send({ type: 'open', key: 'variables.requiredSecrets', place: '0:' });
        const editor = vscode.window.activeTextEditor!;
        assert.match(editor.document.lineAt(editor.selection.active.line).text, /requiredSecrets/);
        await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
        await rewrite(original, () => state().profiles.length === 2);
    });

    it('opens at a setting, in settings.json too, and says what VS Code itself can be set to', async () => {
        await vscode.commands.executeCommand('hurl.openSettings', vscode.Uri.file(f('orders', 'list.hurl')), 'mcp.mutating');
        await shot('vscode-04-at-a-setting');
        await send({ type: 'open', key: 'variables.requiredSecrets', place: '0:' });
        const editor = vscode.window.activeTextEditor!;
        assert.strictEqual(editor.document.uri.fsPath, vscode.Uri.file(file()).fsPath);
        assert.match(editor.document.lineAt(editor.selection.active.line).text, /requiredSecrets/);
        await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
        await send({ type: 'editorSettings' });
        await shot('vscode-05-editor-settings');
        await vscode.commands.executeCommand('workbench.action.closeAllEditors');
        await eventually('the page to close', () => api.settings() === undefined || undefined);
    });
});
