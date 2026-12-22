import * as assert from 'assert';
import * as fs from 'fs';
import * as http from 'http';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import { eventually, shot } from './helpers';
import { Prompts } from './prompts';

/**
 * What a person does that the features don't expect: names that are taken, comments in odd
 * places, Markdown in a notebook, a run that is stopped half-way, edits after a run.
 */
describe('Hostile input', function () {
    this.timeout(90000);
    const prompts = new Prompts();
    const hits: string[] = [];
    let api: HurlExtensionApi;
    let server: http.Server;
    const f = (...p: string[]) => path.join(vscode.workspace.workspaceFolders![0].uri.fsPath, ...p);
    const uri = (...p: string[]) => vscode.Uri.file(f(...p));
    const read = (...p: string[]) => fs.readFileSync(f(...p), 'utf8').replace(/\r\n/g, '\n');
    const exec = async <T = unknown>(id: string, ...args: unknown[]): Promise<T> => vscode.commands.executeCommand<T>(id, ...args);
    const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
    const settings = () => JSON.parse(read('.hurl/settings.json'));

    before(async () => {
        server = http.createServer((req, res) => {
            hits.push(req.url ?? '');
            if (req.url === '/nasty') {
                res.setHeader('Content-Type', 'application/json');
                res.setHeader('X-Html', '<img src=x onerror=alert(1)>');
                res.end(fs.readFileSync(f('nasty.json')));
                return;
            }
            if (req.url === '/token') {
                res.end('tok-<&>-1234');
                return;
            }
            if (req.url === '/me') {
                res.end(req.headers.authorization === 'Bearer tok-<&>-1234' ? 'welcome' : 'who?');
                return;
            }
            const answer = () => {
                res.setHeader('Content-Type', 'application/json');
                res.end(`{"id": 12345678901234567890, "path": ${JSON.stringify(req.url)}}`);
            };
            setTimeout(answer, req.url?.startsWith('/slow') ? 2500 : 0);
        });
        await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
        fs.appendFileSync(f('.hurl/.env'), `host=http://127.0.0.1:${(server.address() as { port: number }).port}\n`);
        api = await vscode.extensions.getExtension<HurlExtensionApi>('schroeder247.hurl')!.activate();
        prompts.install();
    });

    after(() => {
        prompts.uninstall();
        server.closeAllConnections();
        server.close();
    });

    afterEach(async () => {
        prompts.drain();
        await exec('workbench.action.files.saveAll');
        await exec('workbench.action.closeAllEditors');
    });

    it('does not let a rename replace another variable', async () => {
        const root = f();
        const before = [read('.hurl/settings.json'), read('.hurl/.env')];
        prompts.answer('zone');
        await assert.rejects(exec('hurl.var.rename', { type: 'var', layer: { kind: 'settings', root }, name: 'region', value: 'eu-west-1' }), /zone is already set/);
        prompts.answer('second');
        await assert.rejects(exec('hurl.var.rename', { type: 'var', layer: { kind: 'env', root, file: '.env' }, name: 'first', value: '1' }), /second is already set/);
        assert.deepStrictEqual([read('.hurl/settings.json'), read('.hurl/.env')], before);
    });

    it('does not let a renamed profile replace another one', async () => {
        prompts.answer('staging');
        await assert.rejects(exec('hurl.profile.rename', { type: 'profile', root: f(), name: 'dev' }), /staging is already a profile/);
        assert.deepStrictEqual(Object.keys(settings().profiles), ['dev', 'staging']);
        assert.strictEqual(settings().profiles.staging.variables.tier, 'gold');
    });

    it('offers the current value when an added variable exists', async () => {
        prompts.answer('zone', undefined);
        await exec('hurl.var.add', { type: 'layer', layer: { kind: 'settings', root: f() } });
        assert.match(prompts.drain().shown.map((s) => s.text).join('\n'), /zone is already set/);
        assert.strictEqual(settings().variables.inline.zone, 'b');
    });

    it('leaves a settings.json with a syntax error alone', async () => {
        const good = read('.hurl/settings.json');
        const broken = '{\n  "variables": {\n    "inline": { "a": 1 \n  "profiles": {}\n}\n';
        fs.writeFileSync(f('.hurl/settings.json'), broken);
        try {
            prompts.answer('fresh', '1');
            await assert.rejects(exec('hurl.var.add', { type: 'layer', layer: { kind: 'settings', root: f() } }), /syntax error/);
            assert.strictEqual(read('.hurl/settings.json'), broken);
        } finally {
            fs.writeFileSync(f('.hurl/settings.json'), good);
        }
    });

    it('changes an open settings.json that another program has just written', async () => {
        const doc = await vscode.workspace.openTextDocument(uri('.hurl/settings.json'));
        await vscode.window.showTextDocument(doc);
        const saved = settings();
        saved.variables.inline.fromOutside = 'kept';
        fs.writeFileSync(f('.hurl/settings.json'), JSON.stringify(saved, null, 2));
        prompts.answer('area');
        await exec('hurl.var.rename', { type: 'var', layer: { kind: 'settings', root: f() }, name: 'region', value: 'eu-west-1' });
        const inline = settings().variables.inline;
        assert.strictEqual(inline.fromOutside, 'kept');
        assert.strictEqual(inline.area, 'eu-west-1');
        assert.ok(!doc.isDirty);
    });

    it('writes a settings.json whose editor just closed without saving it through VS Code', async () => {
        const doc = await vscode.workspace.openTextDocument(uri('.hurl/settings.json'));
        await vscode.window.showTextDocument(doc);
        await exec('workbench.action.closeActiveEditor');
        const saved = settings();
        saved.variables.inline.afterClose = 'kept';
        fs.writeFileSync(f('.hurl/settings.json'), JSON.stringify(saved, null, 2));
        // VS Code still lists the closed document. A save of it could wait forever.
        let saves = 0;
        const sub = vscode.workspace.onWillSaveTextDocument((e) => { saves += e.document.uri.fsPath === doc.uri.fsPath ? 1 : 0; });
        try {
            prompts.answer('afterwards');
            await exec('hurl.var.rename', { type: 'var', layer: { kind: 'settings', root: f() }, name: 'afterClose', value: 'kept' });
        } finally {
            sub.dispose();
        }
        assert.strictEqual(settings().variables.inline.afterwards, 'kept');
        assert.strictEqual(saves, 0);
        assert.ok(!doc.isDirty);
    });

    it('leaves settings and the keychain alone when Configure Auth is not finished', async () => {
        const before = read('.hurl/settings.json');
        const secrets = await api.secretNames(f('a.hurl'));
        // OAuth 2 up to the client secret, then Escape at the scopes.
        prompts.answer('OAuth 2', 'Every profile', 'Client credentials', 'https://login.example.com/token', 'me', 's3cret');
        await exec('hurl.auth.configure', f());
        assert.strictEqual(read('.hurl/settings.json'), before);
        assert.deepStrictEqual(await api.secretNames(f('a.hurl')), secrets);
    });

    it('keeps the secret other profiles use when one profile gets its own', async () => {
        const before = read('.hurl/settings.json');
        try {
            prompts.answer('Bearer token', 'Every profile', 'shared');
            await exec('hurl.auth.configure', f());
            prompts.answer('Bearer token', 'staging', 'own');
            await exec('hurl.auth.configure', f());
            const s = settings();
            assert.notStrictEqual(s.auth.token.secret, s.profiles.staging.auth.token.secret);
        } finally {
            fs.writeFileSync(f('.hurl/settings.json'), before);
        }
    });

    it('adds an assert to a request whose response line has a comment', async () => {
        await vscode.window.showTextDocument(uri('basic.hurl'));
        await exec('hurl.sendRequest', uri('basic.hurl'), 2);
        await exec('hurl.response.addAssert', { jsonPath: '$.path', value: '"/one"' });
        const doc = await vscode.workspace.openTextDocument(uri('basic.hurl'));
        assert.match(doc.getText().replace(/\r\n/g, '\n'), /HTTP 200 # fine\n\[Asserts\]\njsonpath "\$\.path" == "\/one"\n\nGET/);
        await exec('undo');
    });

    it('keeps each result on its own request while the file is edited', async () => {
        await exec('hurl.runFile', uri('basic.hurl'));
        const ed = await vscode.window.showTextDocument(uri('basic.hurl'));
        const lineOf = (t: string) => ed.document.getText().split('\n').findIndex((l) => l.includes(t)) + 1;
        const two = lineOf('/two');
        assert.ok(two in api.results(ed.document.uri.fsPath));
        await ed.edit((b) => b.insert(new vscode.Position(0, 0), '# one\n# two\n# three\n'));
        assert.ok(lineOf('/two') in api.results(ed.document.uri.fsPath), 'the result moved with its request');
        await vscode.env.clipboard.writeText('');
        await ed.edit((b) => b.replace(ed.document.lineAt(lineOf('/two') - 1).range, 'GET {{host}}/changed'));
        prompts.answer('Send and Copy');
        await exec('hurl.copyAsCurl', ed.document.uri, lineOf('/changed'));
        assert.match(await vscode.env.clipboard.readText(), /changed/);
    });

    it('writes Markdown cells of a notebook as comments', async () => {
        fs.writeFileSync(f('nb.hurl'), 'GET {{host}}/nb1\nHTTP 200\n');
        await exec('hurl.openAsNotebook', uri('nb.hurl'));
        const nb = await eventually('the notebook', () => vscode.window.activeNotebookEditor?.notebook);
        const edit = new vscode.WorkspaceEdit();
        edit.set(nb.uri, [vscode.NotebookEdit.insertCells(nb.cellCount, [
            new vscode.NotebookCellData(vscode.NotebookCellKind.Markup, '# Title\n\nGET ready', 'markdown'),
            new vscode.NotebookCellData(vscode.NotebookCellKind.Code, 'GET {{host}}/nb2\nHTTP 200\n\nGET {{host}}/nb3\nHTTP 200', 'hurl')
        ])]);
        await vscode.workspace.applyEdit(edit);
        // Both requests of the last cell run, also before the notebook is saved.
        hits.length = 0;
        await exec('notebook.cell.execute', { ranges: [{ start: 2, end: 3 }] });
        await eventually('the cell', () => (nb.cellAt(2).executionSummary?.timing?.endTime ? true : undefined));
        assert.deepStrictEqual(hits, ['/nb1', '/nb2', '/nb3']);
        assert.strictEqual(nb.cellAt(2).executionSummary?.success, true);
        await nb.save();
        assert.strictEqual(read('nb.hurl'), 'GET {{host}}/nb1\nHTTP 200\n# # Title\n#\n# GET ready\nGET {{host}}/nb2\nHTTP 200\n\nGET {{host}}/nb3\nHTTP 200\n');
        const left = fs.readdirSync(f(), { recursive: true }).map(String).filter((x) => x.includes('.notebook'));
        assert.deepStrictEqual(left, [], 'the unsaved copy leaves nothing behind');
    });

    it('stops Run Folder from the Testing view', async () => {
        hits.length = 0;
        const done = exec('hurl.runFolder', uri('slow'));
        await eventually('the first request', () => (hits.length ? true : undefined));
        await exec('testing.cancelRun');
        await done;
        await sleep(500);
        assert.deepStrictEqual(hits.length, 1);
        assert.ok(!prompts.shown.some((s) => s.kind === 'error'));
    });

    it('debugs one request from the Testing view by stopping at it', async () => {
        const stops: string[] = [];
        const sub = vscode.debug.registerDebugAdapterTrackerFactory('hurl', {
            createDebugAdapterTracker: () => ({ onDidSendMessage: (m: { event?: string }) => { if (m.event === 'stopped' || m.event === 'terminated') { stops.push(m.event); } } })
        });
        const ed = await vscode.window.showTextDocument(uri('basic.hurl'));
        const line = ed.document.getText().split('\n').findIndex((l) => l.includes('/three'));
        ed.selection = new vscode.Selection(line, 0, line, 0);
        hits.length = 0;
        void exec('testing.debugAtCursor');
        await eventually('a stop', () => stops[0]);
        assert.deepStrictEqual(stops, ['stopped']);
        assert.ok(!hits.includes('/three'));
        await sleep(300); // VS Code reads the stack before commands act on it.
        await vscode.debug.stopDebugging();
        await eventually('the end', () => (vscode.debug.activeDebugSession ? undefined : true));
        sub.dispose();
    });

    it('sends a redacted capture on while debugging, and never shows it', async () => {
        const said: string[] = [];
        let end = false;
        const sub = vscode.debug.registerDebugAdapterTrackerFactory('hurl', {
            createDebugAdapterTracker: () => ({
                onDidSendMessage: (m: { event?: string }) => {
                    said.push(JSON.stringify(m));
                    end = end || m.event === 'terminated';
                }
            })
        });
        try {
            hits.length = 0;
            const ed = await vscode.window.showTextDocument(uri('redacted.hurl'));
            const last = ed.document.getText().split('\n').findIndex((l) => l.startsWith('GET {{host}}/me'));
            vscode.debug.addBreakpoints([new vscode.SourceBreakpoint(new vscode.Location(ed.document.uri, new vscode.Position(last, 0)))]);
            await exec('hurl.debugToHere', ed.document.uri, last + 1);
            await eventually('a stop', () => (said.some((m) => m.includes('"stopped"')) ? true : undefined));
            await sleep(800);
            shot('redacted-in-debugger');
            // The session can end before VS Code hears back from the command, which then rejects.
            void exec('workbench.action.debug.continue').then(undefined, () => undefined);
            await eventually('the end', () => (end ? true : undefined));
            assert.deepStrictEqual(hits, ['/token', '/me']);
            assert.ok(said.some((m) => /\/me/.test(m) && / 200 /.test(m)), 'the request ran');
            assert.ok(!said.some((m) => /failed|Assert/i.test(m) && /welcome/.test(m)), 'the server knew the token');
            assert.ok(!said.join('\n').includes('tok-<&>-1234'), 'the token stays hidden');
        } finally {
            sub.dispose();
            vscode.debug.removeBreakpoints(vscode.debug.breakpoints);
            if (!end) {
                await vscode.debug.stopDebugging();
            }
            await eventually('the session to close', () => (vscode.debug.activeDebugSession ? undefined : true));
        }
    });

    it('draws a hostile response and graph as text', async () => {
        await vscode.window.showTextDocument(uri('nasty.hurl'));
        await exec('hurl.runFile', uri('nasty.hurl'));
        await exec('hurl.showResponse', uri('nasty.hurl'), 2);
        await sleep(1500);
        shot('nasty-response');
        await exec('hurl.showPipeline', uri('nasty.hurl'));
        await sleep(1500);
        shot('nasty-graph');
        await exec('hurl.copyPipelineMermaid', uri('nasty.hurl'));
        const mermaid = await vscode.env.clipboard.readText();
        assert.ok(!mermaid.includes('<script'), mermaid);
        assert.match(mermaid, /tenant/);
    });

    it('shows the profile in the Testing view when it changes', async () => {
        await exec('hurl.profile.use', { type: 'profile', root: f(), name: 'staging' });
        const tree = await eventually('the profile', () => tree0());
        assert.match(tree, /profile staging/);
        await exec('hurl.profile.use', { type: 'profile', root: f(), name: 'staging' });
    });
    let seen = '';
    const tree0 = () => {
        void api.testTree().then((t) => { seen = t; });
        return /profile staging/.test(seen) ? seen : undefined;
    };
});
