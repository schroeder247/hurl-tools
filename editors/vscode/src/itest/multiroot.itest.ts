import * as assert from 'assert';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import { EchoServer, eventually, eventuallyAsync, startEchoServer } from './helpers';

/**
 * A multi-root workspace with two kinds of project: one embedded in an app's repo
 * (`monorepo/api-tests/.hurl`, variables from `.env`) and one that is its own folder
 * (`standalone/.hurl`, variables from `settings.json`). Each file must resolve its own
 * project, wherever it sits.
 */
describe('Hurl in a multi-root workspace', () => {
    const root = path.resolve(__dirname, '../../src/itest/multiroot');
    const embedded = path.join(root, 'monorepo/api-tests/users/list.hurl');
    const standalone = path.join(root, 'standalone/health.hurl');
    let server: EchoServer;
    let api: HurlExtensionApi;

    before(async () => {
        server = await startEchoServer();
        process.env.HURL_VARIABLE_host = server.url;
        for (const p of ['monorepo/api-tests/.hurl/.env.cache', 'standalone/.hurl/.env.cache']) {
            fs.rmSync(path.join(root, p), { force: true });
        }
        api = (await vscode.extensions.getExtension('schroeder247.hurl')!.activate()) as HurlExtensionApi;
    });

    after(() => server.close());

    it('opens both folders', () => {
        assert.deepStrictEqual(vscode.workspace.workspaceFolders?.map((f) => f.name), ['monorepo', 'standalone']);
    });

    it('runs a file nested in an app repo with its project .env, not the app\'s', async () => {
        await vscode.window.showTextDocument(vscode.Uri.file(embedded));
        await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(embedded), 1);
        const run = api.lastRun()!;
        const call = run.files[0]?.entries[0]?.calls[0];
        assert.strictEqual(call?.response.bodyText, 'embedded', run.stderr);
        // Captures are cached in the project's own .hurl/, not the repo root.
        const cache = path.join(root, 'monorepo/api-tests/.hurl/.env.cache');
        assert.ok(fs.existsSync(cache), 'monorepo/api-tests/.hurl/.env.cache exists');
        assert.match(fs.readFileSync(cache, 'utf8'), /who="?embedded/);
        assert.ok(!fs.existsSync(path.join(root, 'monorepo/.hurl')), 'nothing written at the repo root');
    });

    it('leaves the app\'s own .env alone and treats the project\'s as a Hurl environment', async () => {
        const app = await vscode.workspace.openTextDocument(vscode.Uri.file(path.join(root, 'monorepo/.env')));
        const projectUri = vscode.Uri.file(path.join(root, 'monorepo/api-tests/.hurl/.env'));
        await vscode.workspace.openTextDocument(projectUri);
        // VS Code's own dotenv language matches the name first; the extension then claims it.
        await eventually('the project .env to be a Hurl environment', () =>
            vscode.workspace.textDocuments.find((d) => d.uri.toString() === projectUri.toString() && d.languageId === 'hurl-env'), 5000);
        assert.ok(!['hurl', 'hurl-env'].includes(app.languageId), app.languageId);
    });

    it('runs a file in a standalone project with its settings.json variables', async () => {
        await vscode.window.showTextDocument(vscode.Uri.file(standalone));
        await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(standalone), 1);
        const run = api.lastRun()!;
        assert.strictEqual(run.files[0]?.entries[0]?.calls[0]?.response.bodyText, 'standalone', run.stderr);
    });

    it('switches a project\'s profile from the Variables & Profiles view', async () => {
        const project = path.join(root, 'standalone');
        await vscode.commands.executeCommand('hurl.profile.use', { type: 'profile', root: project, name: 'dev' });
        try {
            await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(standalone), 1);
            const run = api.lastRun()!;
            assert.strictEqual(run.files[0]?.entries[0]?.calls[0]?.response.bodyText, 'standalone-dev', run.stderr);
        } finally {
            await vscode.commands.executeCommand('hurl.profile.use', { type: 'profile', root: project, name: 'dev' });
        }
        // The other project keeps its own (default) profile.
        await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(embedded), 1);
        assert.strictEqual(api.lastRun()!.files[0]?.entries[0]?.calls[0]?.response.bodyText, 'embedded');
    });

    it('runs a folder from the Explorer without opening the Testing view first', async function () {
        this.timeout(60000);
        server.hits.length = 0;
        await vscode.commands.executeCommand('hurl.runFolder', vscode.Uri.file(path.join(root, 'monorepo/api-tests/users')));
        await eventually('the folder\'s request', () => (server.hits.includes('/echo/embedded') ? true : undefined));
        assert.ok(!server.hits.includes('/echo/standalone'));
    });

    it('lists the files of a folder that appears, and drops them when it goes', async function () {
        this.timeout(120000);
        await api.testTree();
        // Several times: VS Code often, not always, reports only the folder.
        for (let i = 0; i < 5; i++) {
            const dir = path.join(root, 'monorepo/api-tests', `added-${i}`);
            const listed = async () => (await api.testTree()).includes(`in-added-${i}.hurl`);
            fs.mkdirSync(dir, { recursive: true });
            fs.writeFileSync(path.join(dir, `in-added-${i}.hurl`), 'GET {{host}}/echo/added\n');
            try {
                await eventuallyAsync(`added-${i} in Test Explorer`, async () => ((await listed()) ? true : undefined), 10000);
            } finally {
                fs.rmSync(dir, { recursive: true, force: true });
            }
            await eventuallyAsync(`added-${i} gone from Test Explorer`, async () => ((await listed()) ? undefined : true), 10000);
        }
    });

    it('runs a folder without the values of earlier runs, and a file on its own with them', async function () {
        this.timeout(90000);
        const project = path.join(root, 'monorepo/api-tests');
        const dir = path.join(project, 'whole');
        const cache = path.join(project, '.hurl/.env.cache');
        fs.mkdirSync(dir, { recursive: true });
        const write = (name: string, text: string) => fs.writeFileSync(path.join(dir, name), text);
        write('1-early.hurl', 'GET {{host}}/echo/early-{{late}}\nHTTP 200\n');
        write('2-set.hurl', 'GET {{host}}/echo/new\nHTTP 200\n[Captures]\nlate: body\n');
        write('3-use.hurl', 'GET {{host}}/echo/use-{{late}}\nHTTP 200\n');
        fs.writeFileSync(cache, 'late="old"\n');
        try {
            await eventuallyAsync('the new files in Test Explorer', async () => ((await api.testTree()).includes('3-use.hurl') ? true : undefined), 15000);
            server.hits.length = 0;
            await vscode.commands.executeCommand('hurl.runFolder', vscode.Uri.file(dir));
            assert.deepStrictEqual(server.hits.filter((h) => h.startsWith('/echo/')), ['/echo/new', '/echo/use-new'], 'in order, and nothing with the old value');
            assert.match(fs.readFileSync(cache, 'utf8'), /late="new"/, 'the run saves its values');
            // One of its files, run by itself, continues from them.
            await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(path.join(dir, '1-early.hurl')), 1);
            assert.ok(server.hits.includes('/echo/early-new'), server.hits.join(' '));
        } finally {
            fs.rmSync(dir, { recursive: true, force: true });
        }
    });

    it('shows language server diagnostics in both folders', async function () {
        this.timeout(60000);
        for (const [file, script] of [
            ['monorepo/api-tests/broken.hurl', 'missing-in-monorepo.js'],
            ['standalone/broken.hurl', 'missing-in-standalone.js']
        ]) {
            const uri = vscode.Uri.file(path.join(root, file));
            await vscode.window.showTextDocument(uri);
            await eventually(`diagnostics in ${file}`, () =>
                vscode.languages.getDiagnostics(uri).some((d) => d.message.includes(script)) ? true : undefined
            );
        }
    });

    it('shows CodeLens in both folders', async () => {
        for (const file of [embedded, standalone]) {
            const lenses = await vscode.commands.executeCommand<vscode.CodeLens[]>('vscode.executeCodeLensProvider', vscode.Uri.file(file));
            assert.ok(lenses.some((l) => l.command?.command === 'hurl.sendRequest'), file);
        }
    });

    it('runs every project from Test Explorer', async function () {
        this.timeout(90000);
        server.hits.length = 0;
        // Opening the Testing view discovers the tests, as it does for a user.
        await vscode.commands.executeCommand('workbench.view.testing.focus');
        await new Promise((r) => setTimeout(r, 3000));
        await vscode.commands.executeCommand('testing.runAll');
        await eventually('requests from both projects', () =>
            server.hits.includes('/echo/embedded') && server.hits.includes('/echo/standalone') ? true : undefined,
            60000
        );
    });

    it('asks which project an Add from the sidebar is for, unless a file of one is open', async () => {
        const w = vscode.window as unknown as { showQuickPick: unknown; showInputBox: unknown };
        const saved = { pick: w.showQuickPick, input: w.showInputBox };
        const titles: string[] = [];
        const picked: string[][] = [];
        w.showQuickPick = async (items: readonly vscode.QuickPickItem[], o?: vscode.QuickPickOptions) => {
            titles.push(o?.title ?? '');
            picked.push((await items).map((i) => i.label));
            return undefined;
        };
        w.showInputBox = async () => undefined;
        try {
            await vscode.commands.executeCommand('workbench.action.closeAllEditors');
            await vscode.commands.executeCommand('hurl.profile.add');
            assert.deepStrictEqual(titles, ['Add a profile to which project?']);
            assert.deepStrictEqual(picked[0], ['api-tests', 'standalone']);
            titles.length = 0;
            await vscode.window.showTextDocument(vscode.Uri.file(standalone));
            await vscode.commands.executeCommand('hurl.profile.add');
            assert.deepStrictEqual(titles, [], 'the open file\'s project is used without asking');
        } finally {
            w.showQuickPick = saved.pick;
            w.showInputBox = saved.input;
        }
    });
});
