import * as assert from 'assert';
import * as fs from 'fs';
import * as http from 'http';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import { eventually, eventuallyAsync } from './helpers';

/**
 * API testing automated with script hooks, as a person writes and runs it: a hook typed key
 * by key with completion on the whole hook API, then flows against a local server that
 * chain captures, change a request in @before, check it in @after (passing and failing
 * tests), share the login cookie with another file, and save variables and secrets.
 */
describe('Automating API tests with scripts', function () {
    this.timeout(180000);
    let server: http.Server;
    let api: HurlExtensionApi;
    let flakyHits = 0;

    const ws = () => vscode.workspace.workspaceFolders![0].uri.fsPath;
    const f = (...p: string[]) => path.join(ws(), ...p);
    const uri = (...p: string[]) => vscode.Uri.file(f(...p));

    before(async () => {
        server = http.createServer((req, res) => {
            const chunks: Buffer[] = [];
            req.on('data', (c: Buffer) => chunks.push(c));
            req.on('end', () => {
                res.setHeader('content-type', 'application/json');
                if (req.url?.startsWith('/flaky')) {
                    // Fails the first time, then works: for onError retries.
                    flakyHits++;
                    res.statusCode = flakyHits === 1 ? 503 : 200;
                    res.end(JSON.stringify({ hit: flakyHits }));
                    return;
                }
                if (req.url?.startsWith('/login')) {
                    res.setHeader('set-cookie', 'sid=s-1; Path=/');
                    res.end(JSON.stringify({ user: { id: 42, name: 'Ada' } }));
                    return;
                }
                res.end(JSON.stringify({ url: req.url, headers: req.headers, body: Buffer.concat(chunks).toString('utf8') }));
            });
        });
        await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
        fs.writeFileSync(f('.hurl/.env'), `host=http://127.0.0.1:${(server.address() as { port: number }).port}\n`);
        api = (await vscode.extensions.getExtension('schroeder247.hurl')!.activate()) as HurlExtensionApi;
        // The types follow .hurl/.env, even when the extension started before it was written.
        await eventually('generated hook types with host', () =>
            (fs.existsSync(f('.hurl/types/project.d.ts')) && /\bhost\b/.test(fs.readFileSync(f('.hurl/types/project.d.ts'), 'utf8')) ? true : undefined));
    });

    after(() => {
        server?.close();
    });

    describe('typing a hook key by key', () => {
        // Optional members are listed as `name?`.
        const names = (items: vscode.CompletionItem[]) => items.map((i) => (typeof i.label === 'string' ? i.label : i.label.label).replace(/\?$/, ''));
        /** Types through the editor's `type` command, so trigger characters apply as for a person. */
        const keys = async (text: string) => {
            for (const ch of text) {
                await vscode.commands.executeCommand('type', { text: ch });
            }
        };
        let ed: vscode.TextEditor;
        // The body lines of before() and after() in the file below.
        const bodyLine = (phase: 'before' | 'after') => (phase === 'before' ? 2 : 6);

        before(async () => {
            fs.writeFileSync(f('.hurl/scripts/typed.js'), [
                '/** @param {HurlBeforeContext} ctx */',
                'export function before({ request, project, vars, secrets, cookies, hurl, run }) {',
                '    // before body',
                '}',
                '/** @param {HurlAfterContext} ctx */',
                'export function after({ request, response }) {',
                '    // after body',
                '}',
                ''
            ].join('\n'));
            ed = await vscode.window.showTextDocument(uri('.hurl/scripts/typed.js'));
        });

        // Put both bodies back after each probe, whether it passed or not.
        afterEach(async () => {
            await vscode.commands.executeCommand('hideSuggestWidget');
            await ed.edit((b) => {
                b.replace(ed.document.lineAt(bodyLine('before')).range, '    // before body');
                b.replace(ed.document.lineAt(bodyLine('after')).range, '    // after body');
            });
        });

        const probes: [phase: 'before' | 'after', typed: string, expected: string[]][] = [
            ['before', 'project.variables.', ['host']],
            ['before', 'project.', ['variables', 'sources', 'profile', 'root', 'scope']],
            ['before', 'request.headers.', ['set', 'add', 'delete', 'get', 'getAll']],
            ['before', 'request.query.', ['set', 'delete']],
            ['before', 'request.body.', ['set', 'json', 'text', 'bytes']],
            ['before', 'cookies.', ['get', 'set', 'delete', 'clear', 'all']],
            ['before', 'hurl.', ['newUuid', 'newDate', 'getEnv']],
            ['before', 'run.', ['id', 'os', 'ci', 'phase', 'file']],
            ['before', 'vars.', ['set', 'persist', 'source']],
            ['before', 'secrets.', ['get', 'set', 'names']],
            ['after', 'response.', ['status', 'version', 'cookies', 'timings', 'redirects', 'certificate', 'bytes', 'json']],
            ['after', 'response.headers.', ['get', 'getAll']],
            ['after', 'request.', ['url', 'headers', 'query', 'cookies', 'sent']]
        ];
        for (const [phase, typed, expected] of probes) {
            it(`completes ${typed} in ${phase}()`, async () => {
                const line = bodyLine(phase);
                const indent = '    ';
                await ed.edit((b) => b.replace(ed.document.lineAt(line).range, indent));
                ed.selection = new vscode.Selection(line, indent.length, line, indent.length);
                await keys(typed);
                assert.strictEqual(ed.document.lineAt(line).text, indent + typed);
                const offered = await eventuallyAsync(`completion after ${typed}`, async () => {
                    const list = await vscode.commands.executeCommand<vscode.CompletionList>(
                        'vscode.executeCompletionItemProvider', ed.document.uri, ed.selection.active, '.');
                    const got = names(list.items);
                    return expected.every((n) => got.includes(n)) ? got : undefined;
                }, 60000);
                assert.ok(offered.length > 0);
            });
        }

        it('flags changing a request that was already sent', async () => {
            const line = bodyLine('after');
            await ed.edit((b) => b.replace(ed.document.lineAt(line).range, '    request.headers.set("x", "1");'));
            await ed.document.save();
            const d = await eventually('a type error on the after hook', () =>
                vscode.languages.getDiagnostics(ed.document.uri).find((x) => x.range.start.line === line && /set/.test(x.message)), 60000);
            assert.match(d.message, /Property 'set' does not exist/);
        });
    });

    describe('running scripted flows', () => {
        it('completes a plain script with no export and no types line', async () => {
            const file = f('.hurl/scripts/plain-typed.js');
            fs.writeFileSync(file, 'const s = response.\n');
            const doc = await vscode.workspace.openTextDocument(file);
            await vscode.window.showTextDocument(doc);
            const got = await eventuallyAsync('completion on response. in a plain script', async () => {
                const list = await vscode.commands.executeCommand<vscode.CompletionList>('vscode.executeCompletionItemProvider', doc.uri, new vscode.Position(0, 19));
                const n = (list?.items ?? []).map((x) => (typeof x.label === 'string' ? x.label : x.label.label).replace(/\?$/, ''));
                return n.includes('json') && n.includes('status') ? n : undefined;
            });
            assert.ok(got.includes('headers'), got.join(','));
            await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
            fs.rmSync(file);
        });

        it('chains captures, changes the request in @before and checks it in @after', async () => {
            await vscode.commands.executeCommand('hurl.runFile', uri('flow.hurl'));
            const run = api.lastRun()!;
            const entries = run.files[0]?.entries ?? [];
            assert.strictEqual(entries.length, 2, run.stderr);
            const tests = entries[1].asserts.filter((a) => a.test !== undefined);
            const passed = tests.filter((a) => a.success).map((a) => a.test);
            assert.deepStrictEqual(passed, ['signed', 'old header removed', 'page added', 'body from the chained capture', 'login cookie reused', 'sent as changed'], JSON.stringify(tests));
            const failed = tests.filter((a) => !a.success);
            assert.deepStrictEqual(failed.map((a) => a.test), ['fails on purpose']);
            // Hook tests sit on the hook's line (line 8: `# @after check.js`).
            assert.ok(tests.every((a) => a.line === 8), JSON.stringify(tests));
        });

        it('shows a failed hook test in Problems at the hook line', async () => {
            const d = await eventually('a Problem for the failed hook test', () =>
                vscode.languages.getDiagnostics(uri('flow.hurl')).find((x) => /fails on purpose/.test(x.message)));
            assert.strictEqual(d.range.start.line, 7);
            assert.ok(!vscode.languages.getDiagnostics(uri('flow.hurl')).some((x) => /'signed'/.test(x.message)), 'passing tests are not problems');
        });

        it('saves variables, secrets and cookies the hooks wrote', async () => {
            assert.match(fs.readFileSync(f('.hurl/.env.local'), 'utf8'), /^last_user=42$/m);
            const names = await eventuallyAsync('the hook secret in the keychain', async () => {
                const n = await api.secretNames(f('flow.hurl'));
                return n.includes('api_token') ? n : undefined;
            });
            assert.ok(names.includes('api_token'));
            const jar = fs.readFileSync(f('.hurl/cache/cookies.txt'), 'utf8');
            assert.match(jar, /\tsid\ts-1$/m);
            assert.match(jar, /\ttheme\tdark$/m);
        });

        it('sends the login cookie from another file', async () => {
            fs.writeFileSync(f('other.hurl'), 'GET {{host}}/echo\nHTTP 200\n[Asserts]\njsonpath "$.headers.cookie" contains "sid=s-1"\njsonpath "$.headers.cookie" contains "theme=dark"\n');
            await vscode.commands.executeCommand('hurl.runFile', uri('other.hurl'));
            const run = api.lastRun()!;
            const asserts = run.files[0]?.entries[0]?.asserts ?? [];
            assert.ok(asserts.length >= 2 && asserts.every((a) => a.success), `${JSON.stringify(asserts)}\n${run.stderr}`);
        });

        it('lets the next run use the saved variable', async () => {
            fs.writeFileSync(f('saved.hurl'), 'GET {{host}}/echo?user={{last_user}}\nHTTP 200\n[Asserts]\njsonpath "$.url" contains "user=42"\n');
            await vscode.commands.executeCommand('hurl.runFile', uri('saved.hurl'));
            const run = api.lastRun()!;
            const asserts = run.files[0]?.entries[0]?.asserts ?? [];
            assert.ok(asserts.length > 0 && asserts.every((a) => a.success), `${JSON.stringify(asserts)}\n${run.stderr}`);
        });

        it('loops over another file, retries a flaky request and skips one by choice', async () => {
            // Plain scripts, as Add Script Hook writes them: no export, everything in scope.
            fs.writeFileSync(f('.hurl/scripts/loop.js'), [
                'const seen = [];',
                'for (const n of [1, 2, 3]) {',
                '    const r = hurl.run("item.hurl", { vars: { n }, key: n });',
                '    seen.push(r.captures.url);',
                '    test(`item ${n}`, () => expect(r.passed).toBe(true));',
                '}',
                'vars.set("seen", seen.join(","));',
                ''
            ].join('\n'));
            fs.writeFileSync(f('.hurl/scripts/retry.js'), 'if (event.status === 503) retry();\n');
            fs.writeFileSync(f('.hurl/scripts/gate.js'), 'skip("not on this server");\n');
            fs.writeFileSync(f('item.hurl'), 'GET {{host}}/items/{{n}}\nHTTP 200\n[Captures]\nurl: jsonpath "$.url"\n');
            fs.writeFileSync(f('control.hurl'), [
                '# @after loop.js',
                'GET {{host}}/start',
                'HTTP 200',
                '',
                '# @onError retry.js',
                'GET {{host}}/flaky',
                'HTTP 200',
                '',
                '# @before gate.js',
                'GET {{host}}/optional',
                'HTTP 200',
                '',
                'GET {{host}}/echo?seen={{seen}}',
                'HTTP 200',
                '[Asserts]',
                'jsonpath "$.url" contains "items/3"',
                ''
            ].join('\n'));
            await vscode.commands.executeCommand('hurl.runFile', uri('control.hurl'));
            const run = api.lastRun()!;
            const entries = run.files[0]?.entries ?? [];
            assert.strictEqual(entries.length, 4, `${JSON.stringify(entries.map((e) => e.line))}\n${run.stderr}`);
            const loopTests = entries[0].asserts.filter((a) => a.test !== undefined);
            assert.deepStrictEqual(loopTests.map((a) => [a.test, a.success]), [['item 1', true], ['item 2', true], ['item 3', true]]);
            assert.strictEqual(entries[1].calls[0]?.response.status, 200, 'the retry got through');
            assert.strictEqual(flakyHits, 2);
            assert.strictEqual(entries[2].skipped, 'not on this server');
            assert.strictEqual(entries[2].calls.length, 0);
            assert.ok(entries[3].asserts.every((a) => a.success), JSON.stringify(entries[3].asserts));
            // item.hurl gets {{n}} from the hook, so it is a helper, not a test of its own.
            await vscode.commands.executeCommand('testing.refreshTests');
            let tree = '';
            for (let i = 0; i < 20 && !/control\.hurl/.test(tree); i++) {
                await new Promise((r) => setTimeout(r, 250));
                tree = await api.testTree();
            }
            assert.match(tree, /control\.hurl/);
            assert.doesNotMatch(tree, /item\.hurl/, tree);
            assert.strictEqual(run.exitCode, 0, run.stderr);
        });
    });
});
