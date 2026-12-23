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
        if (ed.document.getText() !== text) {
            // Open from an earlier test, with unsaved typing in it.
            const all = new vscode.Range(0, 0, ed.document.lineCount, 0);
            await ed.edit((b) => b.replace(all, text));
            await ed.document.save();
        }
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
        // Its own file: Enter typed while the previous test's suggestion list is still open
        // would accept a suggestion instead of starting a new line.
        const ed = await openNew('body.hurl', 'POST {{host}}/pets\n');
        await type(ed, '{');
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
    describe('typing like a person', () => {
        const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
        /** Types through the editor's `type` command, one key at a time, so auto-closing,
         * auto-indent and trigger characters apply as they do for a person. */
        const keys = async (text: string) => {
            for (const ch of text) {
                await vscode.commands.executeCommand('type', { text: ch });
            }
        };
        const lineText = (ed: vscode.TextEditor) => ed.document.lineAt(ed.selection.active.line).text;
        const moveTo = (ed: vscode.TextEditor, line: number, ch: number) => {
            ed.selection = new vscode.Selection(line, ch, line, ch);
        };
        /**
         * Opens the suggestion list and accepts its selected item with `command` (what Tab
         * and Enter run), until `done` holds. A try that picks something else is put back
         * as it was: the list fills in as the language server answers.
         */
        const accept = async (
            ed: vscode.TextEditor,
            done: () => boolean,
            what: string,
            command = 'acceptSelectedSuggestion',
            open: string | undefined = 'editor.action.triggerSuggest',
        ) => {
            const original = ed.document.getText();
            const sel = ed.selections;
            let last = '';
            await eventuallyAsync(what, async () => {
                if (open) {
                    await vscode.commands.executeCommand(open);
                    await sleep(800);
                }
                await vscode.commands.executeCommand(command);
                await sleep(150);
                if (done()) {
                    return true;
                }
                last = ed.document.getText();
                await vscode.commands.executeCommand('hideSuggestWidget');
                await vscode.commands.executeCommand('leaveSnippet');
                if (ed.document.getText() !== original) {
                    const all = new vscode.Range(0, 0, ed.document.lineCount, 0);
                    await ed.edit((b) => b.replace(all, original));
                }
                ed.selections = sel;
                return undefined;
            }, 30000).catch(async (e: Error) => {
                const offered = (await complete(ed)).slice(0, 8).map(text).join(' | ');
                throw new Error(`${e.message}; the last try left:\n${last}\nthe server offers here: ${offered}`);
            });
            await vscode.commands.executeCommand('hideSuggestWidget');
        };
        /** A new file with `text`, cursor at its end, focused. */
        const fresh = async (rel: string, text: string) => {
            const ed = await openNew(rel, text);
            await vscode.window.showTextDocument(ed.document);
            return ed;
        };

        before(async () => {
            const editor = vscode.workspace.getConfiguration('editor');
            await editor.update('suggestSelection', 'first', vscode.ConfigurationTarget.Global);
            await editor.update('wordBasedSuggestions', 'off', vscode.ConfigurationTarget.Global);
            await editor.update('tabCompletion', 'on', vscode.ConfigurationTarget.Global);
            await editor.update('autoClosingBrackets', 'always', vscode.ConfigurationTarget.Global);
            await editor.update('autoClosingQuotes', 'always', vscode.ConfigurationTarget.Global);
            await editor.update('suggest.snippetsPreventQuickSuggestions', false, vscode.ConfigurationTarget.Global);
            // Warm up: the server has the schemas once it completes a body.
            const ed = await fresh('warm.hurl', 'POST {{host}}/pets\n{\n  ');
            await completesWith(ed, /"species"/);
        });

        afterEach(async () => {
            await vscode.commands.executeCommand('hideSuggestWidget');
            await vscode.commands.executeCommand('leaveSnippet');
        });

        it('`{{` auto-closes, and accepting a variable with Tab writes one pair of braces', async () => {
            const ed = await fresh('t-var.hurl', '');
            await keys('GET {{');
            assert.strictEqual(lineText(ed), 'GET {{}}', 'auto-closed');
            await keys('ho');
            await accept(ed, () => lineText(ed) === 'GET {{host}}', 'GET {{host}}');
            assert.strictEqual(ed.selection.active.character, 'GET {{host}}'.length, 'cursor after the variable');
        });

        it('completes a variable from a trigger character and from a manual request alike', async () => {
            const ed = await fresh('t-trigger.hurl', 'GET {{');
            const byTrigger = await completesWith(ed, /\bhost\b/, '{');
            const byHand = await completesWith(ed, /\bhost\b/);
            assert.strictEqual(text(byTrigger), text(byHand));
        });

        it('replaces a variable when another is picked inside it, mid-line', async () => {
            const ed = await fresh('t-inside.hurl', 'GET {{nope}}/pets/1\nHTTP 200\n');
            // The name is replaced whole, with no second pair of braces.
            moveTo(ed, 0, 'GET {{'.length);
            await accept(ed, () => /^GET \{\{(?!nope)\w+\}\}\/pets\/1$/.test(ed.document.lineAt(0).text), 'GET {{<another>}}/pets/1');
        });

        it('leaves a typed path alone when it reads like a variable or a snippet', async () => {
            const ed = await fresh('t-path.hurl', '');
            for (const word of ['host', 'get', 'health']) {
                await keys(`GET {{host}}/${word}`);
                await new Promise((r) => setTimeout(r, 600));
                await vscode.commands.executeCommand('acceptSelectedSuggestionOnEnter');
                assert.strictEqual(lineText(ed), `GET {{host}}/${word}`);
                await vscode.commands.executeCommand('hideSuggestWidget');
                await keys('\nHTTP 200\n\n');
            }
        });

        it('offers a schema written while the editor is open', async () => {
            const ed = await fresh('t-new-schema.hurl', 'POST {{host}}/crates\n{');
            assert.ok(!(await complete(ed, '{')).some((i) => /crate_label/.test(text(i))));
            fs.mkdirSync(f('.hurl/schemas/request'), { recursive: true });
            fs.writeFileSync(f('.hurl/schemas/request/crates.schema.json'), JSON.stringify({ type: 'object', 'x-url': '**/crates', properties: { crate_label: { type: 'string' } }, required: ['crate_label'] }));
            await completesWith(ed, /crate_label/, '{');
        });

        it('completes a hyphenated header from a partial prefix and its value with Enter', async () => {
            const ed = await fresh('t-header.hurl', 'POST {{host}}/pets\n');
            await keys('Content-Ty');
            await accept(ed, () => lineText(ed) === 'Content-Type: ', 'Content-Type: ');
            await keys('application/js');
            // Enter runs the same command as Tab when editor.acceptSuggestionOnEnter is on.
            await accept(ed, () => lineText(ed) === 'Content-Type: application/json', 'Content-Type: application/json');
        });

        it('matches lower case and fuzzy prefixes', async () => {
            const ed = await fresh('t-fuzzy.hurl', 'POST {{host}}/pets\n');
            await keys('user-ag');
            await accept(ed, () => lineText(ed) === 'User-Agent: ', 'User-Agent: from user-ag');
            await keys('x\n');
            await keys('cntntlen');
            await accept(ed, () => lineText(ed) === 'Content-Length: ', 'Content-Length: from cntntlen');
        });

        it('inserts a contributed snippet by name, as Insert Snippet does', async () => {
            const ed = await fresh('t-insert.hurl', '');
            await vscode.commands.executeCommand('editor.action.insertSnippet', { langId: 'hurl', name: 'GET Request with ID' });
            await eventually('the snippet', () => (/^GET \{\{host\}\}\/resource\/1$/.test(ed.document.lineAt(0).text) ? true : undefined));
        });

        it('completes a section after `[` auto-closes, without a stray bracket', async () => {
            const ed = await fresh('t-section.hurl', 'GET {{host}}/pets/1\nHTTP 200\n');
            await keys('[');
            assert.strictEqual(lineText(ed), '[]', 'auto-closed');
            await keys('As');
            await accept(ed, () => lineText(ed) === '[Asserts]', '[Asserts]');
            await keys('\n');
            assert.strictEqual(lineText(ed), '', 'no indent after a section header');
            const first = (await complete(ed))[0];
            assert.ok(first && !/^[=!<>]/.test(text(first)), `an empty assert line starts with a query, not ${first && text(first)}`);
        });

        it('completes [Query] from `[Qu` typed in one go, replacing the auto-closed bracket', async () => {
            const ed = await fresh('t-query-section.hurl', 'GET {{host}}/pets\n');
            await keys('[Qu');
            await accept(ed, () => lineText(ed) === '[Query]', '[Query]');
        });

        it('moves an inline query string to [Query] from the request line', async () => {
            const ed = await fresh('t-move-query.hurl', 'GET {{host}}/pets?b=o%27brien&limit=10\nAccept: application/json\nHTTP 200\n');
            const range = new vscode.Range(0, 0, 0, 0);
            const actions = (await vscode.commands.executeCommand<vscode.CodeAction[]>('vscode.executeCodeActionProvider', ed.document.uri, range)) ?? [];
            const move = actions.find((a) => a.title === 'Move query parameters to [Query]');
            assert.ok(move?.edit, `actions: ${actions.map((a) => a.title).join(', ')}`);
            await vscode.workspace.applyEdit(move.edit);
            assert.strictEqual(ed.document.getText(), "GET {{host}}/pets\nAccept: application/json\n[Query]\nb: o'brien\nlimit: 10\nHTTP 200\n");
        });

        it('expands a snippet with Tab (editor.tabCompletion) and from the suggest widget', async () => {
            const ed = await fresh('t-snippet-tab.hurl', 'GET {{host}}/pets/1\nHTTP 200\n');
            const tab = vscode.workspace.getConfiguration('editor', { languageId: 'hurl' }).get<string>('tabCompletion');
            assert.notStrictEqual(tab, 'off', 'Hurl files default editor.tabCompletion to onlySnippets');
            await keys('assert200');
            await vscode.commands.executeCommand('hideSuggestWidget');
            // Tab runs `insertSnippet` (tabCompletion: onlySnippets, the snippet prefix
            // before the cursor) or `insertBestCompletion` (tabCompletion: on).
            const known = new Set(await vscode.commands.getCommands(false));
            const tabCommands = ['insertSnippet', 'insertBestCompletion'].filter((c) => known.has(c));
            await eventuallyAsync('assert200 + Tab expands', async () => {
                for (const c of tabCommands) {
                    if (!/status < 300/.test(ed.document.getText())) {
                        await vscode.commands.executeCommand(c);
                    }
                }
                await sleep(300);
                return /status < 300/.test(ed.document.getText()) ? true : undefined;
            }, 20000).catch(async (e: Error) => {
                const offered = (await complete(ed)).slice(0, 8).map(text).join(' | ');
                throw new Error(`${e.message}\nthe text: ${JSON.stringify(ed.document.getText())}\noffered: ${offered}`);
            });
            assert.match(ed.document.getText(), /\[Asserts\]\nstatus >= 200\nstatus < 300/);
            await vscode.commands.executeCommand('leaveSnippet');
            await ed.edit((b) => b.replace(new vscode.Range(2, 0, ed.document.lineCount, 0), ''));
            ed.selection = new vscode.Selection(2, 0, 2, 0);
            await keys('assert200');
            await accept(ed, () => /status < 300/.test(ed.document.getText()), 'assert200 from the widget');
        });

        it('completes a status code', async () => {
            const ed = await fresh('t-status.hurl', 'GET {{host}}/pets/1\n');
            await keys('HTTP 20');
            await accept(ed, () => /^HTTP 20\d$/.test(lineText(ed)), 'HTTP 20x');
        });

        it('writes the whole JSON body from the schema after `{`, then tabs through its fields', async () => {
            const ed = await fresh('t-body.hurl', 'POST {{host}}/pets\nContent-Type: application/json\n');
            await keys('{');
            assert.strictEqual(lineText(ed), '{}', 'auto-closed');
            await accept(ed, () => /"species"/.test(ed.document.getText()), 'the schema body');
            const doc = () => ed.document.getText();
            assert.strictEqual((doc().match(/\{/g) ?? []).length, (doc().match(/\}/g) ?? []).length, `braces balance:\n${doc()}`);
            await vscode.commands.executeCommand('hideSuggestWidget');
            await keys('Max');
            await vscode.commands.executeCommand('jumpToNextSnippetPlaceholder');
            await keys('cat');
            await vscode.commands.executeCommand('jumpToNextSnippetPlaceholder');
            await keys('4');
            await vscode.commands.executeCommand('leaveSnippet');
            const body = doc().slice(doc().indexOf('{\n'), doc().lastIndexOf('}') + 1);
            assert.deepStrictEqual(JSON.parse(body), { name: 'Max', species: 'cat', age: 4 }, doc());
        });

        it('completes a property inside auto-closed quotes and offers the enum choices', async () => {
            const ed = await fresh('t-prop.hurl', 'POST {{host}}/pets\n{\n  "name": "Rex",\n  ');
            await keys('"');
            assert.strictEqual(lineText(ed).trim(), '""', 'auto-closed');
            await keys('sp');
            await accept(ed, () => /^\s*"species": "(dog|cat|bird)"$/.test(lineText(ed)), '"species": "dog"');
        });

        it('indents on Enter between braces and keeps JSON valid while typed by hand', async () => {
            const ed = await fresh('t-json.hurl', 'POST {{host}}/pets\n');
            await keys('{\n');
            const indent = ed.options.insertSpaces ? ' '.repeat(Number(ed.options.tabSize)) : '\t';
            assert.strictEqual(lineText(ed), indent, 'indented inside the body');
            assert.strictEqual(ed.document.lineAt(ed.selection.active.line + 1).text, '}', 'closing brace on its own line');
            await keys('"name": "Rex",\n"species": "dog"');
            const doc = ed.document.getText();
            assert.deepStrictEqual(JSON.parse(doc.slice(doc.indexOf('\n{') + 1)), { name: 'Rex', species: 'dog' }, doc);
            await ed.document.save();
            await eventually('no schema error', () =>
                vscode.languages.getDiagnostics(ed.document.uri).some((d) => d.severity === vscode.DiagnosticSeverity.Error) ? undefined : true);
        });

        it('undoes an accepted completion back to what was typed, and redoes it', async () => {
            const ed = await fresh('t-undo.hurl', 'POST {{host}}/pets\n');
            await keys('Content-Ty');
            await accept(ed, () => lineText(ed) === 'Content-Type: ', 'Content-Type: ');
            await vscode.commands.executeCommand('undo');
            assert.strictEqual(lineText(ed), 'Content-Ty');
            await vscode.commands.executeCommand('redo');
            assert.strictEqual(lineText(ed), 'Content-Type: ');
        });

        it('accepts one completion at every cursor', async () => {
            const ed = await fresh('t-multi.hurl', 'GET {{host}}/pets/1\nAcc\n\nGET {{host}}/pets/2\nAcc\n');
            ed.selections = [new vscode.Selection(1, 3, 1, 3), new vscode.Selection(4, 3, 4, 3)];
            await accept(ed, () => ed.document.lineAt(1).text === 'Accept: ' && ed.document.lineAt(4).text === 'Accept: ', 'Accept: twice');
            await keys('*/*');
            assert.strictEqual(ed.document.lineAt(4).text, 'Accept: */*');
        });

        it('types `{{` at two cursors at once', async () => {
            const ed = await fresh('t-multi2.hurl', 'GET \nGET ');
            ed.selections = [new vscode.Selection(0, 4, 0, 4), new vscode.Selection(1, 4, 1, 4)];
            await keys('{{host');
            assert.deepStrictEqual([0, 1].map((l) => ed.document.lineAt(l).text), ['GET {{host}}', 'GET {{host}}']);
        });

        it('pastes a request and completes inside the pasted body', async () => {
            const ed = await fresh('t-paste.hurl', '');
            await vscode.env.clipboard.writeText('POST {{host}}/pets\n{\n  "name": "Rex"\n}\nHTTP 201\n');
            await vscode.commands.executeCommand('editor.action.clipboardPasteAction');
            await ed.document.save();
            await eventually('the missing species flagged', () =>
                vscode.languages.getDiagnostics(ed.document.uri).find((d) => /species/.test(d.message)));
            moveTo(ed, 2, ed.document.lineAt(2).text.length);
            await keys(',\n');
            await accept(ed, () => /"species"/.test(lineText(ed)), 'species after the pasted name');
        });

        it('expands a contributed snippet with variables to valid Hurl', async () => {
            const ed = await fresh('t-snippet.hurl', '');
            await keys('getid');
            await accept(ed, () => /^GET \{\{host\}\}\//.test(ed.document.lineAt(0).text), 'the getid snippet');
            await vscode.commands.executeCommand('leaveSnippet');
            await ed.document.save();
            await sleep(1500);
            const errors = vscode.languages.getDiagnostics(ed.document.uri).filter((d) => d.severity === vscode.DiagnosticSeverity.Error);
            assert.deepStrictEqual(errors.map((d) => d.message), [], ed.document.getText());
        });

        it('completes an XML body from `<` and flags malformed XML', async () => {
            const ed = await fresh('t-xml.hurl', 'POST {{host}}/pets\nContent-Type: application/xml\n');
            await keys('<');
            await accept(ed, () => /<\w+>.*<\/\w+>/.test(ed.document.getText()), 'an XML element');
            const bad = await fresh('t-xml-bad.hurl', 'POST {{host}}/pets\nContent-Type: application/xml\n<pet><name>Rex</pet>\nHTTP 201\n');
            await bad.document.save();
            await eventually('an XML error', () =>
                vscode.languages.getDiagnostics(bad.document.uri).find((d) => d.severity === vscode.DiagnosticSeverity.Error));
        });

        it('closes a typed ``` fence once', async () => {
            const ed = await fresh('t-fence.hurl', 'POST {{host}}/graphql\n');
            await keys('```graphql\nquery { pets { name } }\n```\nHTTP 200\n');
            const fences = ed.document.getText().split('\n').filter((l) => l.startsWith('```'));
            assert.deepStrictEqual(fences, ['```graphql', '```'], ed.document.getText());
        });

        it('completes variables inside GraphQL and multiline bodies', async () => {
            const ed = await fresh('t-gql.hurl', 'POST {{host}}/graphql\n```graphql\nquery { pet(id: "") { name } }\n```\nHTTP 200\n');
            moveTo(ed, 2, 'query { pet(id: "'.length);
            await keys('{{ho');
            await accept(ed, () => ed.document.lineAt(2).text === 'query { pet(id: "{{host}}") { name } }', 'a variable in GraphQL');

            const ml = await fresh('t-text.hurl', 'POST {{host}}/notes\n```\nHello \n```\n');
            moveTo(ml, 2, 'Hello '.length);
            await keys('{{ho');
            await accept(ml, () => ml.document.lineAt(2).text === 'Hello {{host}}', 'a variable in a multiline body');
        });

        it('completes variables in [Form] and files in [Multipart]', async () => {
            fs.writeFileSync(f('photo.png'), 'png');
            const ed = await fresh('t-form.hurl', 'POST {{host}}/pets\n[Form]\nowner: ');
            await keys('{{ho');
            await accept(ed, () => lineText(ed) === 'owner: {{host}}', 'a variable in [Form]');
            const mp = await fresh('t-multipart.hurl', 'POST {{host}}/pets\n[Multipart]\nphoto: file,');
            await keys('pho');
            await accept(mp, () => lineText(mp) === 'photo: file,photo.png;', 'photo.png in [Multipart]');
        });

        it('completes a JSONPath inside auto-closed quotes after a run, then a predicate', async () => {
            // get.hurl ran earlier, so its response is cached.
            const g = await fresh('get.hurl', '# @name getPet\nGET {{host}}/pets/1\nHTTP 200\n[Asserts]\n');
            await keys('jsonpath ');
            // The space can open the suggestion list, and `"` would commit its item: close it
            // first, as a person does with Escape, so the quote only auto-closes.
            await vscode.commands.executeCommand('hideSuggestWidget');
            await sleep(300);
            await keys('"');
            // The editor closes the quote; on a busy runner the edit can land a moment later.
            await eventually(`the auto-closed quote (line is ${JSON.stringify(lineText(g))})`, () => (lineText(g) === 'jsonpath ""' ? true : undefined), 5000);
            await keys('$.sp');
            await accept(g, () => lineText(g) === 'jsonpath "$.species"', 'jsonpath "$.species"');
            moveTo(g, g.selection.active.line, lineText(g).length);
            await keys(' ');
            await completesWith(g, /^==/);
        });

        /** A screenshot of the window when HURL_ITEST_SHOTS names a folder. */
        const shot = async (name: string) => {
            const dir = process.env.HURL_ITEST_SHOTS;
            if (!dir) {
                return;
            }
            await sleep(900);
            fs.mkdirSync(dir, { recursive: true });
            try {
                 
                require('child_process').execFileSync('import', ['-window', 'root', path.join(dir, `${name}.png`)]);
            } catch (err) {
                console.log(`screenshot ${name} failed: ${err}`);
            }
        };
        const hover = async (ed: vscode.TextEditor, line: number, ch: number) => {
            const hs = await vscode.commands.executeCommand<vscode.Hover[]>('vscode.executeHoverProvider', ed.document.uri, new vscode.Position(line, ch));
            return hs.flatMap((h) => h.contents.map((c) => (typeof c === 'string' ? c : (c as vscode.MarkdownString).value))).join('\n');
        };

        it('completes an assert line by position: filters with their argument, then predicates', async () => {
            const ed = await fresh('assert-line.hurl', 'GET {{host}}/pets\nHTTP 200\n[Asserts]\nheader "X-Tags" ');
            // After the query: filters and predicates, never queries or non-Hurl words.
            const items = (await complete(ed)).map((i) => (typeof i.label === 'string' ? i.label : i.label.label));
            assert.ok(items.includes('split') && items.includes('==') && items.includes('not'), items.join(' '));
            assert.ok(!items.includes('status') && !items.includes('equals'), items.join(' '));
            if (process.env.HURL_ITEST_SHOTS) {
                await vscode.commands.executeCommand('editor.action.triggerSuggest');
                await sleep(1200);
                await vscode.commands.executeCommand('toggleSuggestionDetails');
                await shot('gap-01-assert-completion');
                await vscode.commands.executeCommand('hideSuggestWidget');
            }
            await keys('spl');
            await accept(ed, () => /split ","/.test(lineText(ed)), 'split with its separator');
            await vscode.commands.executeCommand('leaveSnippet');
            moveTo(ed, 3, lineText(ed).length);
            await keys(' count ');
            await accept(ed, () => /count == /.test(lineText(ed)), '== first after count');
        });

        it('hovers options, filters and functions with the Hurl manual, by role', async () => {
            const ed = await fresh('hovers.hurl', 'POST {{host}}/pets\nX-Id: {{newUuid}}\n[Options]\ntls-min: 1.2\nverbosity: brief\nHTTP 200\n[Asserts]\nregex /(\\d+)/ regex "x" location == "y"\n');
            await eventuallyAsync('option hover', async () => ((await hover(ed, 3, 2)).includes('--tls-min') ? true : undefined));
            assert.match(await hover(ed, 1, 10), /UUID/);
            const line = ed.document.lineAt(7).text;
            assert.match(await hover(ed, 7, 1), /\*\*regex\*\* query/);
            assert.match(await hover(ed, 7, line.indexOf('regex "x"') + 1), /\*\*regex\*\* filter/);
            assert.match(await hover(ed, 7, line.indexOf('location') + 1), /\*\*location\*\* filter/);
            moveTo(ed, 3, 2);
            await vscode.commands.executeCommand('editor.action.showHover');
            await shot('gap-02-option-hover');
            await vscode.commands.executeCommand('editor.action.hideHover').then(undefined, () => undefined);
            await vscode.commands.executeCommand('workbench.action.focusActiveEditorGroup');
            moveTo(ed, 7, line.indexOf('location') + 2);
            await vscode.commands.executeCommand('editor.action.showHover');
            await shot('gap-03-filter-hover');
        });

        it('completes [Options] values by type', async () => {
            const ed = await fresh('options.hurl', 'GET {{host}}/pets\n[Options]\nverbosity: ');
            const items = (await complete(ed)).map((i) => (typeof i.label === 'string' ? i.label : i.label.label));
            assert.deepStrictEqual(items.filter((l) => ['brief', 'verbose', 'debug'].includes(l)), ['brief', 'verbose', 'debug']);
        });

        it('flags an older filter name and fixes it', async () => {
            const ed = await fresh('old-filter.hurl', 'GET {{host}}/pets\nHTTP 200\n[Asserts]\nbytes decode "utf-8" contains "x"\n');
            const d = await eventually('the deprecated hint', () => vscode.languages.getDiagnostics(ed.document.uri).find((x) => /older name/.test(x.message)));
            assert.deepStrictEqual(d.tags, [vscode.DiagnosticTag.Deprecated]);
            const fixes = await vscode.commands.executeCommand<vscode.CodeAction[]>('vscode.executeCodeActionProvider', ed.document.uri, d.range);
            const fix = fixes.find((a) => a.title === 'Change to charsetDecode');
            assert.ok(fix?.edit, fixes.map((a) => a.title).join(', '));
            await vscode.workspace.applyEdit(fix!.edit!);
            assert.match(ed.document.lineAt(3).text, /^bytes charsetDecode "utf-8"/);
            await ed.document.save();
        });

        it('highlights a file with every kind of Hurl construct', async () => {
            await fresh('showcase.hurl', [
                '# @name login',
                'POST {{host}}/login?x=1',
                'Content-Type: application/json',
                'X-Request-Id: {{newUuid}}',
                '{',
                '  "user": "{{user}}", "remember": true, "tries": 3',
                '}',
                'HTTP/2 200',
                '[Captures]',
                'token: header "Authorization" split " " nth 1 redact',
                '[Asserts]',
                'jsonpath "$.name" not isEmpty',
                'header "X-Tags" matches /^a\\/b$/',
                'bytes startsWith hex,efbbbf;',
                'certificate "Expire-Date" daysAfterNow > 15',
                'duration < 1000',
                '',
                'PROPFIND {{host}}/dav',
                '[Options]',
                'retry-interval: 500ms',
                'verbosity: debug',
                '[Multipart]',
                'photo: file,cat.png; image/png',
                '```graphql',
                'query Pet($id: ID) { pet(id: $id) { name } }',
                '```',
                'HTTP *',
                '[Asserts]',
                'body == `Hello {{name}}`',
                '',
            ].join('\n'));
            moveTo(vscode.window.activeTextEditor!, 0, 0);
            await shot('gap-04-highlighting');
        });

        it('completes in a hook script by accepting, not just listing', async () => {
            const doc = await vscode.workspace.openTextDocument(uri('.hurl/scripts/check.js'));
            const ed = await vscode.window.showTextDocument(doc);
            const line = doc.getText().split('\n').findIndex((l) => l.includes('return pet;'));
            moveTo(ed, line, 4);
            await keys('pet.spe');
            await accept(ed, () => ed.document.lineAt(line).text.includes('pet.species'), 'pet.species');
            await vscode.commands.executeCommand('workbench.action.files.revert');
        });
    });
});
