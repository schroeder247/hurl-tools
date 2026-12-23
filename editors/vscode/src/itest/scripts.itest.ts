import * as assert from 'assert';
import { execFileSync } from 'child_process';
import * as crypto from 'crypto';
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

    const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
    /** A screenshot of the window when HURL_ITEST_SHOTS names a folder. */
    const shot = async (name: string, settle = 1200) => {
        const dir = process.env.HURL_ITEST_SHOTS;
        if (!dir) {
            return;
        }
        await sleep(settle);
        fs.mkdirSync(dir, { recursive: true });
        try {
            execFileSync('import', ['-window', 'root', path.join(dir, `${name}.png`)]);
        } catch (err) {
            console.log(`screenshot ${name} failed: ${err}`);
        }
    };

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
            // The 503 that retry.js retried is a retry, not an error, in the output.
            assert.match(run.stderr, /retry: Assert status code \(attempt 1, retried by retry\.js\)/, run.stderr);
            assert.doesNotMatch(run.stderr, /^error:/m, run.stderr);
        });

        it('signs a request with hurl.hmac and the standard Web Crypto calls', async () => {
            fs.writeFileSync(f('.hurl/scripts/hmac.js'), [
                '// @before: sign the body with a shared secret, two ways.',
                'const payload = `1700000000.${request.method}.${request.body.text()}`;',
                'request.headers.set("X-Signature", hurl.hmac("sha256", "s3cret", payload, "base64"));',
                'request.headers.set("X-Content-SHA256", hurl.hash("sha256", request.body.text()));',
                'const enc = new TextEncoder();',
                'const key = await crypto.subtle.importKey("raw", enc.encode("s3cret"), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);',
                'const sig = await crypto.subtle.sign("HMAC", key, enc.encode(payload));',
                'request.headers.set("X-Signature-Web", btoa(String.fromCharCode(...new Uint8Array(sig))));',
                ''
            ].join('\n'));
            fs.writeFileSync(f('signed.hurl'), '# @before hmac.js\nPOST {{host}}/orders\n{"item":"book"}\nHTTP 200\n');
            await vscode.commands.executeCommand('workbench.action.closeAllEditors');
            await vscode.commands.executeCommand('notifications.clearAll');
            const doc = await vscode.workspace.openTextDocument(uri('.hurl/scripts/hmac.js'));
            await vscode.window.showTextDocument(doc);
            // The new API is typed: no problems in the script.
            await sleep(3000);
            const problems = vscode.languages.getDiagnostics(doc.uri).filter((d) => d.severity === vscode.DiagnosticSeverity.Error);
            assert.deepStrictEqual(problems.map((d) => d.message), []);
            const line = 2;
            const at = doc.lineAt(line).text.indexOf('hmac(') + 1;
            const hovers = await vscode.commands.executeCommand<vscode.Hover[]>('vscode.executeHoverProvider', doc.uri, new vscode.Position(line, at));
            const hoverText = hovers.flatMap((h) => h.contents.map((c) => (typeof c === 'string' ? c : c.value))).join('\n');
            assert.match(hoverText, /HMAC/, hoverText);
            const editor = vscode.window.activeTextEditor!;
            editor.selection = new vscode.Selection(line, at, line, at);
            await vscode.commands.executeCommand('editor.action.showHover');
            await shot('crypto-1-hover');

            await vscode.commands.executeCommand('hurl.runFile', uri('signed.hurl'));
            const run = api.lastRun()!;
            assert.strictEqual(run.exitCode, 0, run.stderr);
            const body = JSON.parse(run.files[0].entries[0].calls[0].response.bodyText ?? '{}') as { headers: Record<string, string> };
            const payload = '1700000000.POST.{"item":"book"}';
            const expected = crypto.createHmac('sha256', 's3cret').update(payload).digest('base64');
            assert.strictEqual(body.headers['x-signature'], expected);
            assert.strictEqual(body.headers['x-signature-web'], expected);
            assert.strictEqual(body.headers['x-content-sha256'], crypto.createHash('sha256').update('{"item":"book"}').digest('hex'));
        });

        it('uses what another file captured, set and answered', async () => {
            fs.mkdirSync(f('auth'), { recursive: true });
            fs.writeFileSync(f('.hurl/scripts/tenant.js'), 'vars.set("tenant", "acme");\n');
            fs.writeFileSync(f('auth/1-login.hurl'), [
                '# @name signin', '# @after tenant.js', 'GET {{host}}/login', 'HTTP 200', '[Captures]', 'user_id: jsonpath "$.user.id"', ''
            ].join('\n'));
            fs.writeFileSync(f('auth/2-orders.hurl'), [
                '# @before who.js', 'GET {{host}}/{{tenant}}/orders/{{user_id}}', 'HTTP 200', '[Asserts]',
                'jsonpath "$.url" == "/acme/orders/42"', 'jsonpath "$.headers[\'x-user\']" == "Ada"', ''
            ].join('\n'));
            const script = ['const signin = steps.from("auth/1-login.hurl").signin;', 'request.headers.set("X-User", signin.response.json().user.name);', ''];
            fs.writeFileSync(f('.hurl/scripts/who.js'), script.join('\n'));

            // Values of other files are no mistake, before anything ran.
            const orders = await vscode.window.showTextDocument(uri('auth/2-orders.hurl'));
            await sleep(3000);
            assert.deepStrictEqual(vscode.languages.getDiagnostics(orders.document.uri).map((d) => d.message), []);

            await vscode.commands.executeCommand('hurl.runFile', uri('auth/1-login.hurl'));
            assert.strictEqual(api.lastRun()!.exitCode, 0, api.lastRun()!.stderr);
            await vscode.commands.executeCommand('hurl.runFile', uri('auth/2-orders.hurl'));
            assert.strictEqual(api.lastRun()!.exitCode, 0, api.lastRun()!.stderr);

            // The file, its request and the response's fields complete and are typed.
            await eventually('types of the login file', () =>
                (fs.readFileSync(f('.hurl/types/project.d.ts'), 'utf8').includes('"auth/1-login.hurl"') ? true : undefined));
            const ed = await vscode.window.showTextDocument(uri('.hurl/scripts/who.js'), { viewColumn: vscode.ViewColumn.One });
            const offered = (line: number, after: string) => eventuallyAsync(`completion after ${after}`, async () => {
                const at = new vscode.Position(line, ed.document.lineAt(line).text.indexOf(after) + after.length);
                const list = await vscode.commands.executeCommand<vscode.CompletionList>('vscode.executeCompletionItemProvider', ed.document.uri, at);
                const got = list.items.map((i) => (typeof i.label === 'string' ? i.label : i.label.label).replace(/\?$/, ''));
                return got.includes({ 'from("': 'auth/1-login.hurl', 'hurl").': 'signin', 'user.': 'name' }[after]!) ? got : undefined;
            });
            await offered(0, 'from("');
            await offered(0, 'hurl").');
            await offered(1, 'user.');
            const errors = vscode.languages.getDiagnostics(ed.document.uri).filter((d) => d.severity === vscode.DiagnosticSeverity.Error);
            assert.deepStrictEqual(errors.map((d) => d.message), []);
            const dot = ed.document.lineAt(1).text.indexOf('user.') + 'user.'.length;
            ed.selection = new vscode.Selection(1, dot, 1, dot);
            await vscode.commands.executeCommand('editor.action.triggerSuggest');
            await shot('pass-1-steps-from');
            await vscode.commands.executeCommand('hideSuggestWidget');
            await vscode.window.showTextDocument(uri('auth/2-orders.hurl'), { viewColumn: vscode.ViewColumn.One });
            await shot('pass-2-next-file');

            // The same in one run from the terminal, with nothing kept from before.
            for (const kept of ['.hurl/.env.cache', '.hurl/cache']) {
                fs.rmSync(f(kept), { recursive: true, force: true });
            }
            const terminal = vscode.window.createTerminal({ name: 'hurl-tools', cwd: ws() });
            terminal.show();
            terminal.sendText('hurl-tools run auth > passed.txt 2>&1; cat passed.txt');
            const text = await eventually('the run in the terminal', () => {
                const t = fs.existsSync(f('passed.txt')) ? fs.readFileSync(f('passed.txt'), 'utf8') : '';
                return /2 files/.test(t) ? t : undefined;
            }, 60000);
            assert.match(text, /2 passed, 0 failed/, text);
            await shot('pass-3-terminal');
            terminal.dispose();
        });

        it('puts the extension\'s hurl-tools on PATH in the integrated terminal', async () => {
            const out = f('terminal-version.txt');
            // A request that fails once and passes on the retry its @onError script asks for.
            fs.writeFileSync(f('retried.hurl'), '# @onError retry.js\nGET {{host}}/flaky\nHTTP 200\n');
            flakyHits = 0;
            await vscode.commands.executeCommand('workbench.action.closeAllEditors');
            await vscode.commands.executeCommand('notifications.clearAll');
            const terminal = vscode.window.createTerminal({ name: 'hurl-tools', cwd: ws() });
            terminal.show();
            await vscode.commands.executeCommand('workbench.action.toggleMaximizedPanel');
            // Works in bash, zsh and PowerShell alike.
            terminal.sendText('hurl-tools --version; hurl-tools --version > terminal-version.txt; hurl-tools run retried.hurl');
            const text = await eventually('hurl-tools --version in the terminal', () => {
                if (!fs.existsSync(out)) {
                    return undefined;
                }
                // PowerShell writes UTF-16.
                const t = fs.readFileSync(out).toString('utf8').replace(/\0/g, '');
                return /hurl-tools/.test(t) ? t : undefined;
            }, 60000);
            assert.match(text, /hurl-tools \d/);
            await eventually('the retried request ran from the terminal', () => (flakyHits >= 2 ? true : undefined), 60000);
            await shot('terminal-1-path-and-retry', 2500);
            await vscode.commands.executeCommand('workbench.action.toggleMaximizedPanel');
            terminal.dispose();
        });
    });
});
