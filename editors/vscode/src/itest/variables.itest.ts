import * as assert from 'assert';
import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import type { VarCell, VariablesState } from '../variablesModel';
import type { VariablesMessage } from '../variablesView';
import { eventually } from './helpers';

/**
 * The variable editor on a workspace with two projects: what it lists, and that each change
 * lands in the file (or keychain) the value comes from and nowhere else.
 *
 * Set HURL_ITEST_SHOTS to a folder to save a screenshot at each checkpoint.
 */
describe('Variable editor', function () {
    this.timeout(60000);
    let api: HurlExtensionApi;
    const ws = () => vscode.workspace.workspaceFolders![0].uri.fsPath;
    const f = (...p: string[]) => path.join(ws(), ...p);
    const read = (...p: string[]) => fs.readFileSync(f(...p), 'utf8').replace(/\r\n/g, '\n');
    const state = (): VariablesState => api.variables()!.state!;
    const send = (m: VariablesMessage) => api.variables()!.send(m);
    const row = (name: string) => state().groups.flatMap((g) => g.rows).find((r) => r.name === name)!;
    const groupOf = (name: string) => state().groups.find((g) => g.rows.some((r) => r.name === name))?.id;
    const target = (label: string, group = 'This project') => state().targets.find((t) => t.label.startsWith(label) && t.group === group)!.id;
    const set = (c: VarCell, value: string) => send({ type: 'set', id: c.id, value });
    const shot = async (name: string) => {
        const dir = process.env.HURL_ITEST_SHOTS;
        if (dir) {
            await new Promise((r) => setTimeout(r, 1200));
            fs.mkdirSync(dir, { recursive: true });
            execFileSync('import', ['-window', 'root', path.join(dir, `${name}.png`)]);
        }
    };

    before(async () => {
        // As a run with captures leaves it.
        fs.writeFileSync(f('orders/.hurl/.env.cache'), 'last_order="ord_981"\n');
        api = await vscode.extensions.getExtension<HurlExtensionApi>('schroeder247.hurl')!.activate();
        await vscode.commands.executeCommand('workbench.action.closeAuxiliaryBar');
        await vscode.commands.executeCommand('notifications.clearAll');
        await vscode.window.showTextDocument(vscode.Uri.file(f('orders', 'list.hurl')));
        await vscode.commands.executeCommand('hurl.vars.openEditor');
        await eventually('the variables', () => (api.variables()?.state && !state().offline ? true : undefined));
    });

    it('lists every place the open file\'s project reads, and which value wins', async () => {
        assert.strictEqual(state().root, f('orders'));
        assert.strictEqual(row('host').value, 'https://orders.example.com');
        assert.deepStrictEqual(row('host').others.map((o) => [o.value, o.relation]).sort(), [
            ['http://localhost:3000', 'profile'], ['https://api.example.com', 'overridden'], ['https://staging.example.com', 'profile']]);
        assert.deepStrictEqual(['host', 'page_size', 'region', 'build_id', 'last_order', 'first_order', 'api_token', 'shell_token'].map(groupOf),
            ['level0', 'level0', 'level1', 'system', 'cache', 'files', 'secrets', 'secrets']);
        assert.ok(!JSON.stringify(state()).includes('LEAK'), 'secrets of the shell stay out of the page');
        await shot('01-editor');
    });

    it('saves each value where it is stored', async () => {
        await set(row('host'), 'https://orders.test/v2?a=1&b="x"');
        assert.strictEqual(read('orders/.hurl/.env'), '# Orders API\nexport host="https://orders.test/v2?a=1&b="x""\ncustomer_id=42\n');
        assert.strictEqual(row('host').value, 'https://orders.test/v2?a=1&b="x"', 'the language server reads back what was typed');
        await set(row('region'), 'us-east-1');
        assert.match(read('.hurl/.env'), /region=us-east-1/);
        await set(row('page_size'), '50');
        assert.match(read('orders/.hurl/settings.json'), /\/\/ What every request here uses[\s\S]*"page_size": 50,/);
        await set(row('host').others.find((o) => o.note === 'dev')!, 'http://localhost:4000');
        assert.match(read('orders/.hurl/settings.json'), /"dev": \{ "variables": \{ "host": "http:\/\/localhost:4000" \} \}/);
        await shot('02-saved');
    });

    it('takes the last change back, unless the file changed since', async () => {
        const before = read('orders/.hurl/.env');
        await send({ type: 'delete', id: row('customer_id').id });
        assert.ok(!read('orders/.hurl/.env').includes('customer_id'));
        await send({ type: 'undo' });
        assert.strictEqual(read('orders/.hurl/.env'), before);
        assert.strictEqual(row('customer_id').value, '42');
        // Several changes come back one by one, newest first.
        await send({ type: 'delete', id: row('customer_id').id });
        await send({ type: 'delete', id: row('host').id });
        await send({ type: 'undo' });
        assert.ok(row('host') && !row('customer_id'));
        await send({ type: 'undo' });
        assert.strictEqual(read('orders/.hurl/.env'), before);
        // Changed by something else since: Undo keeps that.
        await send({ type: 'delete', id: row('customer_id').id });
        fs.appendFileSync(f('orders/.hurl/.env'), '# from git\n');
        await send({ type: 'undo' });
        assert.match(read('orders/.hurl/.env'), /# from git/);
        assert.strictEqual(state().lastChange, undefined);
        fs.writeFileSync(f('orders/.hurl/.env'), before);
        await eventually('the file as it was', () => row('customer_id'));
    });

    it('adds a variable to the place picked, and only there', async () => {
        await send({ type: 'add', target: target('.env.local'), name: 'trace', value: 'on' });
        assert.strictEqual(read('orders/.hurl/.env.local'), 'trace=on\n');
        await send({ type: 'undo' });
        assert.ok(!fs.existsSync(f('orders/.hurl/.env.local')), 'undo removes the file it made');
        // The value from the environment stays as it is; the project gets its own.
        await send({ type: 'add', target: target('.env'), name: 'build_id', value: 'mine' });
        assert.strictEqual(groupOf('build_id'), 'level0');
        assert.strictEqual(row('build_id').others[0].editable, false);
        const text = read('orders/.hurl/.env');
        await send({ type: 'add', target: target('.env'), name: 'build_id', value: 'again' });
        await send({ type: 'add', target: target('.env'), name: 'not a name', value: 'x' });
        assert.strictEqual(read('orders/.hurl/.env'), text, 'a name that is taken or not valid changes nothing');
    });

    it('keeps secrets in the keychain and out of files and the page', async () => {
        assert.strictEqual(row('api_token').set, false);
        await set(row('api_token'), 'LEAK-typed');
        assert.strictEqual(row('api_token').set, true);
        assert.deepStrictEqual(await api.secretNames(f('orders', 'list.hurl')), ['api_token']);
        assert.ok(!JSON.stringify(state()).includes('LEAK'));
        for (const file of ['orders/.hurl/.env', 'orders/.hurl/settings.json', '.hurl/.env']) {
            assert.ok(!read(file).includes('LEAK'), file);
        }
        await vscode.commands.executeCommand('notifications.clearAll');
        await shot('03-secret-set');
    });

    it('follows the profile, files changed elsewhere, and the project picked', async () => {
        await send({ type: 'profile', name: 'staging' });
        await eventually('the profile\'s value', () => (groupOf('host') === 'profile' ? true : undefined));
        assert.strictEqual(row('host').value, 'https://staging.example.com');
        await shot('04-profile');
        await send({ type: 'profile', name: '' });
        fs.appendFileSync(f('orders/.hurl/.env'), 'from_git=1\n');
        await eventually('the new line', () => row('from_git'));
        await send({ type: 'project', root: f('billing') });
        assert.strictEqual(row('currency').value, 'USD');
        await shot('05-billing');
        await send({ type: 'project', root: '/etc' });
        assert.strictEqual(state().root, f('billing'), 'only projects of the workspace open');
        await send({ type: 'project', root: f('orders') });
    });

    it('leaves files alone that it could damage', async () => {
        // Unsaved typing in the same file.
        const doc = await vscode.workspace.openTextDocument(f('orders/.hurl/.env'));
        const edit = new vscode.WorkspaceEdit();
        edit.insert(doc.uri, new vscode.Position(0, 0), '# typing\n');
        await vscode.workspace.applyEdit(edit);
        const disk = read('orders/.hurl/.env');
        await set(row('customer_id'), '7');
        assert.strictEqual(read('orders/.hurl/.env'), disk);
        assert.ok(doc.isDirty);
        await vscode.window.showTextDocument(doc);
        await vscode.commands.executeCommand('workbench.action.files.revert');
        await vscode.commands.executeCommand('hurl.vars.openEditor');

        const good = fs.readFileSync(f('orders/.hurl/settings.json'), 'utf8');
        fs.writeFileSync(f('orders/.hurl/settings.json'), good.replace('"profiles":', '"profiles"'));
        await eventually('the broken file', () => (state().broken.length ? true : undefined));
        const bad = read('orders/.hurl/settings.json');
        await send({ type: 'add', target: target('settings.json'), name: 'x', value: '1' });
        assert.strictEqual(read('orders/.hurl/settings.json'), bad);
        await shot('06-broken');
        fs.writeFileSync(f('orders/.hurl/settings.json'), good);
        await eventually('the fixed file', () => (state().broken.length ? undefined : true));
    });
});
