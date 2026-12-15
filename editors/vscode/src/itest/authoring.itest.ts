import * as assert from 'assert';
import * as fs from 'fs';
import * as http from 'http';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import { eventually, eventuallyAsync } from './helpers';
import { Prompts } from './prompts';

/**
 * Writing .hurl files the way a person does, after pulling an OpenAPI description:
 * text is typed into the editor a piece at a time, and completion, hover and
 * diagnostics are asked for where the cursor is, as the editor would. Checks that the
 * synced schemas, the cache and the hook types reach IntelliSense.
 */
describe('Authoring with IntelliSense', function () {
    this.timeout(120000);
    const prompts = new Prompts();
    let server: http.Server;
    let api: HurlExtensionApi;

    const ws = () => vscode.workspace.workspaceFolders![0].uri.fsPath;
    const f = (...p: string[]) => path.join(ws(), ...p);
    const uri = (...p: string[]) => vscode.Uri.file(f(...p));

    /** Opens (creating if needed) a file, cursor at its end. */
    const openNew = async (rel: string, text = '') => {
        fs.writeFileSync(f(rel), text);
        const ed = await vscode.window.showTextDocument(uri(rel));
        const end = ed.document.lineAt(ed.document.lineCount - 1).range.end;
        ed.selection = new vscode.Selection(end, end);
        return ed;
    };
    /** Types `text` at the cursor, one keystroke-sized piece at a time. */
    const type = async (ed: vscode.TextEditor, text: string) => {
        for (const piece of text.match(/\n|[^\n]{1,3}/g) ?? []) {
            const at = ed.selection.active;
            await ed.edit((b) => b.insert(at, piece), { undoStopBefore: false, undoStopAfter: false });
            const end = ed.document.positionAt(ed.document.offsetAt(at) + piece.length);
            ed.selection = new vscode.Selection(end, end);
        }
    };
    const complete = async (ed: vscode.TextEditor, trigger?: string) => {
        const list = await vscode.commands.executeCommand<vscode.CompletionList>(
            'vscode.executeCompletionItemProvider', ed.document.uri, ed.selection.active, trigger);
        return list.items;
    };
    const text = (i: vscode.CompletionItem) =>
        `${typeof i.label === 'string' ? i.label : i.label.label} ${typeof i.insertText === 'string' ? i.insertText : i.insertText?.value ?? ''}`;
    /** Retries completion until one item matches: the server may still be loading schemas. */
    const completesWith = (ed: vscode.TextEditor, want: RegExp, trigger?: string) =>
        eventuallyAsync(`a completion matching ${want}`, async () => (await complete(ed, trigger)).find((i) => want.test(text(i))));

    before(async () => {
        server = http.createServer((req, res) => {
            res.setHeader('content-type', 'application/json');
            if (req.method === 'POST') {
                res.statusCode = 201;
                req.pipe(res);
                return;
            }
            res.end(JSON.stringify({ id: 1, name: 'Rex', species: 'dog', age: 3 }));
        });
        await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
        fs.writeFileSync(f('.hurl/.env'), `host=http://127.0.0.1:${(server.address() as { port: number }).port}\n`);
        api = (await vscode.extensions.getExtension('schroeder247.hurl')!.activate()) as HurlExtensionApi;
        await vscode.workspace.getConfiguration('hurl.sync').update('previewChanges', false, vscode.ConfigurationTarget.Global);
        prompts.install();
        prompts.answer('pets.openapi.yaml', 'pets');
        assert.strictEqual(await vscode.commands.executeCommand('hurl.sync.pull'), true, 'pulled the description');
        assert.ok(fs.existsSync(f('.hurl/schemas/generated/pets.addPet.request.schema.json')));
    });

    after(() => {
        prompts.uninstall();
        server.close();
    });

    it('completes {{variables}} while typing a URL', async () => {
        const ed = await openNew('write.hurl');
        await type(ed, 'POST {{');
        await completesWith(ed, /\bhost\b/);
    });

    it('offers the whole request body from the synced schema after typing {', async () => {
        const ed = vscode.window.activeTextEditor!;
        await type(ed, 'host}}/pets\n{');
        const item = await completesWith(ed, /"species"/);
        assert.match(text(item), /"name"/, 'the snippet has the required fields');
    });

    it('completes body properties not written yet, with enum choices', async () => {
        const ed = await openNew('props.hurl', 'POST {{host}}/pets\n{\n  "name": "Rex",\n  ');
        const species = await completesWith(ed, /"species"/);
        assert.match(text(species), /dog/, 'enum values are offered');
        const all = (await complete(ed)).map(text).join('\n');
        assert.doesNotMatch(all, /^"name"/m, 'name is already in the body');
    });

    it('flags a body that breaks the schema', async () => {
        const ed = await openNew('bad.hurl', 'POST {{host}}/pets\n{\n  "name": "Rex"\n}\nHTTP 201\n');
        await eventually('a schema error on the body', () =>
            vscode.languages.getDiagnostics(ed.document.uri).find((d) => /species/.test(d.message) && d.severity === vscode.DiagnosticSeverity.Error));
    });

    it('completes JSONPath in asserts from the last response', async () => {
        const ed = await openNew('get.hurl', '# @name getPet\nGET {{host}}/pets/1\nHTTP 200\n');
        const before = api.lastRun();
        await vscode.commands.executeCommand('hurl.runFile', ed.document.uri);
        await eventually('the run', () => (api.lastRun() !== before ? api.lastRun() : undefined));
        await vscode.window.showTextDocument(ed.document);
        const end = ed.document.lineAt(ed.document.lineCount - 1).range.end;
        ed.selection = new vscode.Selection(end, end);
        await type(ed, '[Asserts]\njsonpath "$.');
        await completesWith(ed, /\bspecies\b/, '.');
    });

    it('shows where a variable comes from on hover', async () => {
        const doc = await vscode.workspace.openTextDocument(uri('get.hurl'));
        const at = doc.positionAt(doc.getText().indexOf('{{host}}') + 3);
        const hovers = await eventuallyAsync('a hover', async () => {
            const h = await vscode.commands.executeCommand<vscode.Hover[]>('vscode.executeHoverProvider', doc.uri, at);
            return h.length ? h : undefined;
        });
        const shown = hovers.flatMap((h) => h.contents.map((c) => (typeof c === 'string' ? c : c.value))).join('\n');
        assert.match(shown, /\.env/, shown);
    });

    it('types hook scripts from the cached response of a named request', async () => {
        const doc = await vscode.workspace.openTextDocument(uri('.hurl/scripts/check.js'));
        const ed = await vscode.window.showTextDocument(doc);
        const line = doc.getText().split('\n').findIndex((l) => l.includes('return pet;'));
        ed.selection = new vscode.Selection(line, 4, line, 4);
        await type(ed, 'pet.');
        await eventuallyAsync('hook completion for pet.', async () =>
            (await complete(ed, '.')).find((i) => (typeof i.label === 'string' ? i.label : i.label.label) === 'species'), 60000);
    });
});
