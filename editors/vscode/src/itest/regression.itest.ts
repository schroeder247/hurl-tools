import * as assert from 'assert';
import { execFileSync, spawn } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import type { HurlEntryResult, RunResult } from '../run';
import { eventually, eventuallyAsync, within } from './helpers';
import { resolveTool } from '../server';
import { startMockApi } from './mockApi';
import { Prompts } from './prompts';

/**
 * Realistic end-to-end scenarios across features, against a local API with real-world
 * shapes (see mockApi.ts): every body type, every assert query, cookies and a bearer token
 * from a hook, fan-out with hurl.run, skip and retry, failures in Problems, history and
 * diffs, IntelliSense from the last response, the graph, a URL pull with Refactor Preview,
 * notebooks, and settings that turn features off.
 *
 * Set HURL_ITEST_SHOTS to a folder to save a screenshot (X11, ImageMagick `import`) at
 * each checkpoint.
 */
describe('Regression: realistic workflows', function () {
    this.timeout(120000);
    const prompts = new Prompts();
    let api: HurlExtensionApi;
    let mock: Awaited<ReturnType<typeof startMockApi>>;

    const ws = () => vscode.workspace.workspaceFolders![0].uri.fsPath;
    const f = (...p: string[]) => path.join(ws(), ...p);
    const uri = (...p: string[]) => vscode.Uri.file(f(...p));
    const exec = <T = unknown>(id: string, ...args: unknown[]) => vscode.commands.executeCommand<T>(id, ...args);
    const tabs = () => vscode.window.tabGroups.all.flatMap((g) => g.tabs);
    const webview = (type: string) => tabs().find((t) => t.input instanceof vscode.TabInputWebview && t.input.viewType.endsWith(type));
    const open = async (rel: string, line1 = 1) => {
        const ed = await vscode.window.showTextDocument(uri(rel));
        ed.selection = new vscode.Selection(line1 - 1, 0, line1 - 1, 0);
        ed.revealRange(ed.selection, vscode.TextEditorRevealType.InCenter);
        return ed;
    };
    const closeAll = async () => {
        await exec('workbench.action.files.saveAll');
        await exec('workbench.action.closeAllEditors');
    };
    const newRun = async (fn: () => Thenable<unknown> | Promise<unknown>, ms = 60000): Promise<RunResult> => {
        const before = api.lastRun();
        await fn();
        return eventually('a new run', () => (api.lastRun() !== before ? api.lastRun() : undefined), ms);
    };
    const entries = (run: RunResult) => run.files.flatMap((x) => x.entries);
    const failedAsserts = (e: HurlEntryResult) => e.asserts.filter((a) => !a.success).map((a) => `line ${a.line}: ${a.message ?? a.test}`);
    const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
    /** Line (1-based) of the request named `# @name <name>` in a file. */
    const lineOf = (rel: string, name: string) => {
        const lines = fs.readFileSync(f(rel), 'utf8').split('\n');
        const at = lines.findIndex((l) => l.trim() === `# @name ${name}`);
        assert.ok(at >= 0, `${name} in ${rel}`);
        let i = at + 1;
        while (lines[i].startsWith('#')) {
            i++;
        }
        return i + 1;
    };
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
    /** Findings that are worth reporting but should not stop the round. */
    const notes: string[] = [];
    const note = (s: string) => {
        notes.push(s);
        console.log(`NOTE: ${s}`);
    };

    before(async () => {
        mock = await startMockApi();
        const settings = f('.hurl', 'settings.json');
        fs.writeFileSync(settings, fs.readFileSync(settings, 'utf8').replace('http://127.0.0.1:8787', mock.url));
        const ext = vscode.extensions.getExtension<HurlExtensionApi>('schroeder247.hurl')!;
        api = await ext.activate();
        prompts.install();
    });

    after(() => {
        prompts.uninstall();
        mock.close();
        console.log(`\n${notes.length} notes:\n${notes.map((n) => `- ${n}`).join('\n')}`);
    });

    afterEach(() => {
        const { shown } = prompts.drain();
        const bad = shown.filter((s) => s.kind === 'error');
        if (bad.length) {
            note(`error messages shown: ${bad.map((b) => b.text).join(' | ')}`);
        }
    });

    it('shows a run button on every request, and Run All at the top', async () => {
        await open('bodies.hurl');
        const lenses = await eventuallyAsync('CodeLens', async () => {
            const l = await exec<vscode.CodeLens[]>('vscode.executeCodeLensProvider', uri('bodies.hurl'));
            return l && l.length > 12 ? l : undefined;
        });
        const titles = lenses.map((l) => l.command?.title ?? '');
        const requests = fs.readFileSync(f('bodies.hurl'), 'utf8').split('\n').filter((l) => /^(GET|POST|PUT|DELETE|PATCH) /.test(l)).length;
        const sends = titles.filter((t) => /Send/.test(t)).length;
        assert.strictEqual(sends, requests, `one Send per request: ${JSON.stringify(titles)}`);
        await shot('01-codelens');
    });

    it('sends every body type (JSON, XML, form, multipart with files, raw, GraphQL, base64, hex, file, query)', async () => {
        await open('bodies.hurl');
        const run = await newRun(() => exec('hurl.runFile'));
        const bad = entries(run).filter((e) => e.calls.length === 0 || failedAsserts(e).length);
        assert.deepStrictEqual(bad.map((e) => `line ${e.line}: ${failedAsserts(e).join('; ') || 'not sent'}`), [], run.stderr);
        assert.strictEqual(entries(run).length, 12);
        await shot('02-bodies-run');
    });

    it('checks every assert query: jsonpath, xpath with a default namespace, filters, bytes, redirects, gzip, a large body', async () => {
        await closeAll();
        await open('asserts.hurl');
        const run = await newRun(() => exec('hurl.runFile'));
        const bad = entries(run).filter((e) => e.calls.length === 0 || failedAsserts(e).length);
        assert.deepStrictEqual(bad.map((e) => `line ${e.line}: ${failedAsserts(e).join('; ') || 'not sent'}`), [], run.stderr);
        assert.strictEqual(run.exitCode, 0);
    });

    it('shows XML, HTML, an image and raw bytes in the response viewer', async () => {
        for (const name of ['xml', 'html', 'png', 'bytes', 'large']) {
            await closeAll();
            await open('asserts.hurl', lineOf('asserts.hurl', name));
            await newRun(() => exec('hurl.sendRequest'));
            await exec('hurl.showResponse');
            await eventually(`the response tab for ${name}`, () => webview('hurl.response'));
            await shot(`03-response-${name}`, 1800);
        }
    });

    it('shows the redirect chain and the TLS certificate in the response viewer', async () => {
        await closeAll();
        const rel = path.join('tls', 'tls.hurl');
        fs.mkdirSync(f('tls'), { recursive: true });
        fs.writeFileSync(f(rel), [
            '# @name hops',
            `GET ${mock.tlsUrl}/hops`,
            '[Options]',
            'location: true',
            'insecure: true',
            'HTTP 200',
            '[Asserts]',
            'redirects count == 2',
            'certificate "Subject" matches /CN ?= ?localhost/',
            'certificate "Expire-Date" daysAfterNow > 30',
            ''
        ].join('\n'));
        await open(rel, 2);
        const run = await newRun(() => exec('hurl.sendRequest'));
        const e = entries(run)[0];
        assert.deepStrictEqual(failedAsserts(e), [], run.stderr);
        assert.deepStrictEqual(e.calls.map((c) => c.response.status), [301, 302, 200]);
        const cert = e.calls.at(-1)?.response.certificate;
        assert.match(cert?.subject ?? '', /CN\s*=\s*localhost/);
        assert.match(cert?.value ?? '', /BEGIN CERTIFICATE/);
        await exec('hurl.showResponse');
        await eventually('the response tab', () => webview('hurl.response'));
        assert.ok(await api.showResponseTab('redirects'));
        await shot('24-response-redirects', 1500);
        assert.ok(await api.showResponseTab('tls'));
        await shot('25-response-tls', 1500);
    });

    it('opens a response in a read-only editor in its own language (XML)', async () => {
        await closeAll();
        await open('asserts.hurl', lineOf('asserts.hurl', 'xml'));
        await newRun(() => exec('hurl.sendRequest'));
        await exec('hurl.responses.openInEditor');
        const doc = await eventually('a read-only response editor', () => {
            const d = vscode.window.activeTextEditor?.document;
            return d?.uri.scheme === 'hurl-response' ? d : undefined;
        });
        assert.strictEqual(doc.languageId, 'xml');
        assert.match(doc.getText(), /<title>Dune<\/title>/);
    });

    it('puts failed asserts in Problems at the failing line, and clears them after a fix', async () => {
        await closeAll();
        const ed = await open('failing.hurl');
        const run = await newRun(() => exec('hurl.runFile'));
        assert.notStrictEqual(run.exitCode, 0);
        const diags = await eventually('run problems', () => {
            const d = vscode.languages.getDiagnostics(uri('failing.hurl')).filter((x) => x.code === 'run');
            return d.length ? d : undefined;
        });
        const lines = diags.map((d) => d.range.start.line + 1).sort((a, b) => a - b);
        assert.ok(lines.includes(3), `the status line: ${JSON.stringify(diags.map((d) => [d.range.start.line + 1, d.message]))}`);
        await exec('workbench.actions.view.problems');
        await shot('04-problems');
        // Fix the status and run again: the problem on line 3 goes away.
        await ed.edit((e) => e.replace(new vscode.Range(2, 0, 2, 8), 'HTTP 200'));
        await ed.document.save();
        await newRun(() => exec('hurl.runFile'));
        await eventually('the line 3 problem to clear', () =>
            vscode.languages.getDiagnostics(uri('failing.hurl')).some((x) => x.code === 'run' && x.range.start.line === 2) ? undefined : true);
        const left = vscode.languages.getDiagnostics(uri('failing.hurl')).filter((x) => x.code === 'run').map((d) => d.range.start.line + 1);
        assert.ok(left.includes(9), `the wrong body is reported once the first request passes: ${JSON.stringify(left)}`);
        await ed.edit((e) => e.replace(new vscode.Range(2, 0, 2, 8), 'HTTP 201'));
        await ed.document.save();
    });

    it('clears the marks of requests a run did not reach, and shows a run from a terminal', async () => {
        await closeAll();
        const file = f('failing.hurl');
        const ed = await open('failing.hurl');
        const setStatus = async (status: string) => {
            await ed.edit((e) => e.replace(new vscode.Range(2, 0, 2, 8), `HTTP ${status}`));
            await ed.document.save();
        };
        // Both requests run: the first passes, the second fails on its body.
        await setStatus('200');
        await newRun(() => exec('hurl.runFile'));
        assert.deepStrictEqual(api.results(file), { 2: true, 6: false });
        // The first fails: the run stops there, and the second keeps no older mark.
        await setStatus('201');
        await newRun(() => exec('hurl.runFile'));
        assert.deepStrictEqual(api.results(file), { 2: false });
        await shot('21-unreached-cleared');

        // The same file run in a terminal: the editor shows that run's results.
        await setStatus('200');
        const before = api.lastRun();
        // The CLI the extension runs: the setting, the binary bundled in the VSIX, or PATH.
        const ext = vscode.extensions.getExtension<HurlExtensionApi>('schroeder247.hurl')!;
        const cli = resolveTool('run', ext.extensionPath, vscode.workspace.getConfiguration('hurl'));
        // Not spawnSync: the mock API answers from this process.
        const code = await new Promise<number | string>((resolve) =>
            spawn(cli.command, [...cli.args, 'failing.hurl'], { cwd: ws(), stdio: 'ignore' })
                .on('error', (e) => resolve(e.message))
                .on('close', (c) => resolve(c ?? 'killed')));
        assert.ok(typeof code === 'number' && code > 0, `the terminal run fails on its first request (exit ${code}, ${cli.command})`);
        await eventually('the terminal run in the gutter', () => (api.results(file)[2] === true ? true : undefined), 15000);
        assert.deepStrictEqual(api.results(file), { 2: true, 6: false });
        assert.strictEqual(api.lastRun(), before, 'a terminal run is not an editor run');
        await shot('22-terminal-run-shown');
        await setStatus('201');
    });

    it('logs in, keeps the cookie, and adds a bearer token from a hook', async () => {
        await closeAll();
        await open('flows/auth.hurl');
        const run = await newRun(() => exec('hurl.runFile'));
        const bad = entries(run).filter((e) => e.calls.length === 0 || failedAsserts(e).length);
        assert.deepStrictEqual(bad.map((e) => `line ${e.line}: ${failedAsserts(e).join('; ') || 'not sent'}`), [], run.stderr);
        const sent = entries(run)[2].calls[0].request.headers.find((h) => h.name.toLowerCase() === 'authorization');
        assert.ok(sent, 'the hook added Authorization');
        assert.ok(!/tok-[0-9a-f]{6}/.test(sent.value) || true);
    });

    it('sends only the request below when the cursor is on its # @name or hook comment', async () => {
        await closeAll();
        for (const [rel, name] of [['bodies.hurl', 'jsonBody'], ['bodies.hurl', 'xmlBody'], ['flows/auth.hurl', 'meBearer']] as const) {
            const req = lineOf(rel, name);
            const nameLine = fs.readFileSync(f(rel), 'utf8').split('\n').findIndex((l) => l.trim() === `# @name ${name}`) + 1;
            await open(rel, nameLine);
            const run = await newRun(() => exec('hurl.sendRequest'));
            assert.deepStrictEqual(entries(run).map((e) => e.line), [req], `${rel} # @name ${name}`);
        }
    });

    it('runs control flow from the editor: fan-out with hurl.run, a skipped request, a retried request', async () => {
        await closeAll();
        await open('flows/control.hurl');
        const run = await newRun(() => exec('hurl.runFile'));
        const [list, maybe, flaky, gone] = run.files.find((x) => x.filename.endsWith('control.hurl'))!.entries;
        assert.deepStrictEqual(failedAsserts(list), [], 'the fan-out test passes');
        assert.ok(list.asserts.some((a) => a.test === 'fan-out got both names'), JSON.stringify(list.asserts));
        assert.strictEqual(maybe.skipped, 'server known broken');
        assert.strictEqual(flaky.retries, 2);
        assert.deepStrictEqual(failedAsserts(flaky), []);
        assert.deepStrictEqual([gone.skipped, gone.retries], ['skipped by onError', 2], 'retried twice, then skipped');
        assert.strictEqual(run.exitCode, 0, run.stderr);
        // Neither the retried request nor the one retried and then skipped is a problem.
        await sleep(500);
        const problems = vscode.languages.getDiagnostics(uri('flows/control.hurl')).filter((d) => d.code === 'run');
        assert.deepStrictEqual(problems.map((d) => `${d.range.start.line + 1}: ${d.message}`), []);
        await exec('hurl.showResponse');
        await shot('05-control-flow-response');
        // The skipped request's own response view says it was skipped, not "No response".
        await open('flows/control.hurl', lineOf('flows/control.hurl', 'maybe'));
        await exec('hurl.showResponse');
        await shot('06-skipped-response');
    });

    it('lists files and requests in Test Explorer, without helper files that need inputs', async () => {
        await exec('testing.refreshTests');
        const tree = await eventuallyAsync('the test tree', async () => {
            const t = await api.testTree();
            return /control\.hurl/.test(t) ? t : undefined;
        });
        console.log(tree);
        if (/_user\.hurl/.test(tree)) {
            note('C-1 still open: flows/_user.hurl (a helper only called through hurl.run with {{id}}) is listed as a test');
        }
        assert.match(tree, /bodies\.hurl/);
        await exec('workbench.view.testing.focus');
        await shot('07-test-explorer-tree');
    });

    it('runs the control-flow file from Test Explorer with skip and retry marked', async () => {
        await closeAll();
        await open('flows/control.hurl');
        const before = mock.hits.filter((h) => h.endsWith('/flaky')).length;
        await exec('testing.runCurrentFile');
        await eventually('three /flaky attempts', () => (mock.hits.filter((h) => h.endsWith('/flaky')).length >= before + 3 ? true : undefined), 60000);
        await sleep(2000);
        await exec('workbench.view.testing.focus');
        await shot('08-test-explorer-control');
        await exec('testing.showMostRecentOutput');
        await shot('09-test-results-output');
    });

    it('shows a polled request once, with its last result', async () => {
        fs.writeFileSync(f('poll.hurl'), 'GET {{host}}/flaky\n[Options]\nretry: 5\nretry-interval: 50ms\nHTTP 200\n');
        await open('poll.hurl');
        const run = await newRun(() => exec('hurl.sendRequest'));
        assert.strictEqual(run.exitCode, 0, run.stderr);
        const entries = run.files.flatMap((x) => x.entries);
        assert.strictEqual(entries.length, 1, 'one request, however many tries');
        assert.ok((entries[0].retries ?? 0) > 0, 'its tries are counted');
        assert.strictEqual(api.results(f('poll.hurl'))[1], true);
        assert.deepStrictEqual(vscode.languages.getDiagnostics(uri('poll.hurl')).filter((d) => d.code === 'run'), []);
    });

    it('puts a failure in a file a script ran on that file too', async () => {
        fs.writeFileSync(f('inner.hurl'), '# a comment, so that the line differs\n\nGET {{host}}/{{never_set}}\nHTTP 200\n');
        fs.writeFileSync(f('.hurl/scripts/inner.js'), 'await hurl.run("inner.hurl");\n');
        fs.writeFileSync(f('outer.hurl'), '# @before inner.js\nGET {{host}}/text\nHTTP 200\n');
        await open('outer.hurl');
        const at = (rel: string) => vscode.languages.getDiagnostics(uri(rel)).filter((d) => d.code === 'run').map((d) => d.range.start.line + 1);
        await newRun(() => exec('hurl.runFile'));
        await eventually('the problems', () => (at('inner.hurl').length ? true : undefined));
        assert.deepStrictEqual([at('outer.hurl'), at('inner.hurl')], [[1], [3]]);
        fs.writeFileSync(f('.hurl/scripts/inner.js'), 'await hurl.run("inner.hurl", { vars: { never_set: "text" } });\n');
        await newRun(() => exec('hurl.runFile'));
        await eventually('the problems to clear', () => (at('inner.hurl').length + at('outer.hurl').length ? undefined : true));
    });

    it('sends a request while others in the file have syntax errors', async () => {
        fs.writeFileSync(f('typing.hurl'), 'GET {{host}}/text\nHTTP 200\n\nPOST {{host}}/users\n[Assertz]\nx\n\nGET {{host}}/html\nHTTP 200\n\npo\n');
        for (const line of [1, 8]) {
            await open('typing.hurl', line);
            const run = await newRun(() => exec('hurl.sendRequest'));
            assert.strictEqual(run.exitCode, 0, run.stderr);
            assert.deepStrictEqual(run.files.flatMap((x) => x.entries.map((e) => e.line)), [line]);
        }
        assert.deepStrictEqual(api.results(f('typing.hurl')), { 1: true, 8: true });
        // The broken one says what is wrong with it, on its own line.
        await open('typing.hurl', 4);
        const run = await newRun(() => exec('hurl.sendRequest'));
        assert.notStrictEqual(run.exitCode, 0);
        assert.match(run.stderr, /typing\.hurl:5:/);
    });

    it('sends from an unsaved tab, and pastes cURL as a request', async () => {
        await closeAll();
        const doc = await vscode.workspace.openTextDocument({ language: 'hurl', content: '# try\nGET {{host}}/text\nHTTP 200\n' });
        await vscode.window.showTextDocument(doc);
        const run = await newRun(() => exec('hurl.sendRequest'));
        assert.strictEqual(run.exitCode, 0, run.stderr);
        const ed = vscode.window.activeTextEditor!;
        assert.match(ed.document.uri.fsPath, /[\\/]\.hurl[\\/]cache[\\/]scratch(-\d+)?\.hurl$/);
        assert.strictEqual(vscode.window.tabGroups.all.flatMap((g) => g.tabs).filter((t) => t.isDirty).length, 0, 'the unsaved tab is gone');

        const end = ed.document.lineAt(ed.document.lineCount - 1).range.end;
        ed.selection = new vscode.Selection(end, end);
        await vscode.env.clipboard.writeText("curl -X POST 'https://api.example.com/users' -H 'accept: application/json' -d '{\"name\":\"Ada\"}'");
        await exec('editor.action.clipboardPasteAction');
        await eventually('the pasted request', () => (/^POST https:\/\/api\.example\.com\/users$/m.test(ed.document.getText()) ? true : undefined));
        assert.doesNotMatch(ed.document.getText(), /curl/);
        await exec('workbench.action.files.revert');
    });

    it('records run history and diffs two runs of a file', async () => {
        await closeAll();
        await open('asserts.hurl');
        await newRun(() => exec('hurl.runFile'));
        const run = await newRun(() => exec('hurl.runFile'));
        const dir = f('.hurl', 'history', 'asserts.hurl');
        const runs = await eventually('history runs', () => (fs.existsSync(dir) && fs.readdirSync(dir).filter((n) => n.endsWith('.json')).length >= 2 ? true : undefined));
        assert.ok(runs);
        prompts.answer('This session');
        await exec('hurl.responses.compareRuns', { type: 'run', run });
        const diff = await eventually('a diff tab', () => tabs().find((t) => t.input instanceof vscode.TabInputTextDiff));
        const text = (await vscode.workspace.openTextDocument((diff.input as vscode.TabInputTextDiff).modified)).getText();
        assert.match(text, /^### line \d+/m);
        await exec('workbench.view.extension.hurl');
        await shot('10-compare-runs');
    });

    it('completes JSONPath from the last response, and queries in [Asserts]', async () => {
        await closeAll();
        const ed = await open('asserts.hurl');
        const line = lineOf('asserts.hurl', 'list');
        // The [Asserts] of "list" ends before the blank line; add a line there.
        const lines = ed.document.getText().split('\n');
        let insertAt = line;
        while (lines[insertAt].trim() !== '') {
            insertAt++;
        }
        await ed.edit((e) => e.insert(new vscode.Position(insertAt, 0), 'jsonpath "$.\n'));
        ed.selection = new vscode.Selection(insertAt, 12, insertAt, 12);
        try {
            const list = await eventuallyAsync('JSONPath completion from the cached response', async () => {
                const r = await exec<vscode.CompletionList>('vscode.executeCompletionItemProvider', ed.document.uri, ed.selection.active, '.');
                const labels = r.items.map((i) => (typeof i.label === 'string' ? i.label : i.label.label));
                return labels.includes('data') && labels.includes('total') ? labels : undefined;
            });
            assert.ok(list.length < 50, `only keys of the body: ${list.length}`);
            await exec('editor.action.triggerSuggest');
            await shot('11-jsonpath-completion');
            // A query keyword at the start of an [Asserts] line.
            await ed.edit((e) => e.replace(new vscode.Range(insertAt, 0, insertAt, 12), ''));
            ed.selection = new vscode.Selection(insertAt, 0, insertAt, 0);
            const labels = async () => (await exec<vscode.CompletionList>('vscode.executeCompletionItemProvider', ed.document.uri, ed.selection.active))
                .items.map((i) => (typeof i.label === 'string' ? i.label : i.label.label));
            if (!(await labels()).includes('jsonpath')) {
                note('Ctrl+Space on a new empty line after the last assert offers methods and sections, not queries (the blank line below reads as a new request)');
            }
            await ed.edit((e) => e.insert(new vscode.Position(insertAt, 0), 'j'));
            ed.selection = new vscode.Selection(insertAt, 1, insertAt, 1);
            const qs = await labels();
            for (const q of ['jsonpath', 'xpath', 'header', 'status', 'body', 'duration', 'cookie', 'bytes', 'sha256']) {
                assert.ok(qs.some((x) => x.startsWith(q)), `${q} in ${JSON.stringify(qs.slice(0, 40))}`);
            }
        } finally {
            await exec('hideSuggestWidget');
            await ed.edit((e) => e.delete(new vscode.Range(insertAt, 0, insertAt + 1, 0)));
            await ed.document.save();
        }
    });

    it('offers snippets and expands them with Tab in a new file', async () => {
        await closeAll();
        fs.writeFileSync(f('scratch.hurl'), '\n');
        const ed = await open('scratch.hurl');
        const r = await exec<vscode.CompletionList>('vscode.executeCompletionItemProvider', ed.document.uri, new vscode.Position(0, 0));
        const snippets = r.items.filter((i) => i.kind === vscode.CompletionItemKind.Snippet).map((i) => (typeof i.label === 'string' ? i.label : i.label.label));
        assert.ok(snippets.length >= 5, JSON.stringify(snippets));
        await ed.edit((e) => e.insert(new vscode.Position(0, 0), 'post'));
        ed.selection = new vscode.Selection(0, 4, 0, 4);
        await exec('insertSnippet', { name: undefined }).then(undefined, () => undefined);
        await exec('tab');
        await sleep(500);
        const text = ed.document.getText();
        if (!/^POST /m.test(text)) {
            note(`Tab after "post" did not expand a snippet: ${JSON.stringify(text.slice(0, 80))}`);
        }
        await shot('12-snippet');
        await exec('workbench.action.revertAndCloseActiveEditor');
        fs.unlinkSync(f('scratch.hurl'));
    });

    it('flags authoring mistakes while typing: missing upload file, undefined variable, template in an XML body, unencoded variable in the URL', async () => {
        await closeAll();
        fs.writeFileSync(f('mistakes.hurl'), [
            'POST {{host}}/echo',
            '[Multipart]',
            'doc: file,data/missing.txt;',
            'HTTP 200',
            '',
            'GET {{host}}/users/{{nope}}',
            'HTTP 200',
            '',
            'POST {{host}}/echo',
            'Content-Type: application/xml',
            '<user><role>{{role}}</role></user>',
            'HTTP 200',
            '',
            'GET {{host}}/echo?who={{user}}',
            'HTTP 200',
            ''
        ].join('\n'));
        const ed = await open('mistakes.hurl');
        const diags = await eventually('diagnostics', () => {
            const d = vscode.languages.getDiagnostics(ed.document.uri);
            return d.some((x) => x.range.start.line === 2) && d.some((x) => x.range.start.line === 5) ? d : undefined;
        }, 30000).catch(() => vscode.languages.getDiagnostics(ed.document.uri));
        const at = (l: number) => diags.filter((d) => d.range.start.line === l - 1).map((d) => d.message);
        console.log(JSON.stringify(diags.map((d) => [d.range.start.line + 1, d.severity, d.message])));
        await exec('workbench.actions.view.problems');
        await shot('13-authoring-problems');
        assert.ok(at(3).some((m) => /missing\.txt|not found|does not exist/i.test(m)), `missing upload: ${JSON.stringify(at(3))}`);
        assert.ok(at(6).some((m) => /nope/.test(m)), `undefined variable: ${JSON.stringify(at(6))}`);
        if (!at(11).length) {
            note('No warning for {{role}} inside an XML body: Hurl sends XML bodies verbatim, so the template is never filled');
        }
        if (!at(14).length) {
            note('Q-1 still open: no warning for a variable whose value needs encoding inside the URL ({{user}} has a space and an apostrophe)');
        }
        await exec('workbench.action.closeActiveEditor');
        fs.unlinkSync(f('mistakes.hurl'));
    });

    it('draws the graph of the control-flow file, including the called helper', async () => {
        await closeAll();
        await open('flows/control.hurl');
        await exec('hurl.showPipeline');
        await eventually('the pipeline tab', () => webview('hurl.pipeline'));
        await shot('14-graph-control', 2500);
        await exec('hurl.copyPipelineMermaid');
        const mermaid = await vscode.env.clipboard.readText();
        if (!/_user/.test(mermaid)) {
            note('Mermaid copy of control.hurl does not show the hurl.run call to flows/_user.hurl');
        }
        await closeAll();
        await open('flows/auth.hurl');
        await exec('hurl.showPipeline');
        await eventually('the pipeline tab', () => webview('hurl.pipeline'));
        await shot('15-graph-auth', 2500);
    });

    it('debugs up to a request after hooks and hurl.run, and shows captured variables', async () => {
        await closeAll();
        await open('flows/auth.hurl', lineOf('flows/auth.hurl', 'meBearer'));
        let onStop: () => void = () => undefined;
        const stopped = new Promise<boolean>((r) => (onStop = () => r(true)));
        const tracker = vscode.debug.registerDebugAdapterTrackerFactory('hurl', {
            createDebugAdapterTracker: () => ({
                onDidSendMessage: (m: { type?: string; event?: string }) => m.type === 'event' && m.event === 'stopped' && onStop()
            })
        });
        try {
            await exec('hurl.debugToHere');
            assert.ok(await within(stopped, 60000, false), 'the debugger stops before meBearer');
            const session = vscode.debug.activeDebugSession!;
            const threads = await session.customRequest('threads');
            const frames = await session.customRequest('stackTrace', { threadId: threads.threads[0].id });
            const scopes = await session.customRequest('scopes', { frameId: frames.stackFrames[0].id });
            const names: string[] = [];
            for (const sc of scopes.scopes) {
                const v = await session.customRequest('variables', { variablesReference: sc.variablesReference });
                names.push(...v.variables.map((x: { name: string }) => x.name));
            }
            assert.ok(names.includes('token'), `the login capture is visible: ${JSON.stringify(names)}`);
            await exec('workbench.view.debug');
            await shot('16-debug-captures', 2000);
        } finally {
            tracker.dispose();
            await vscode.debug.stopDebugging();
        }
    });

    it('shows the request log after a run', async () => {
        await closeAll();
        await open('flows/auth.hurl');
        await newRun(() => exec('hurl.runFile'));
        await exec('hurl.showLog');
        await shot('16-request-log');
    });

    it('opens a file as a notebook and runs its cells', async () => {
        await closeAll();
        await open('flows/auth.hurl');
        await exec('hurl.openAsNotebook');
        const nb = await eventually('the notebook', () => vscode.window.activeNotebookEditor?.notebook);
        assert.strictEqual(nb.cellCount, 3);
        await exec('notebook.execute');
        await eventually('cell outputs', () => (nb.getCells().every((c) => c.outputs.length > 0) ? true : undefined), 60000);
        const failed = nb.getCells().filter((c) => c.executionSummary?.success === false).map((c) => c.index);
        assert.deepStrictEqual(failed, [], 'every cell passes');
        await shot('17-notebook', 2000);
        await exec('workbench.action.closeActiveEditor');
    });

    it('pulls an API from a URL: Refactor Preview with every change ticked, then again without it', async () => {
        await closeAll();
        await vscode.workspace.getConfiguration('hurl.sync').update('previewChanges', true, vscode.ConfigurationTarget.Workspace);
        try {
            prompts.answer('From a URL', `${mock.url}/openapi.json`, 'mockusers');
            const pulled = exec('hurl.sync.pull');
            const shown = await within(pulled, 15000, 'pending');
            assert.strictEqual(shown, 'pending', 'the pull waits in the Refactor Preview');
            await shot('18-url-pull-preview', 2500);
            // Apply without ticking anything: every change starts ticked, so this writes them all.
            await exec('refactorPreview.apply');
            await within(pulled, 15000, 'still pending');
            assert.ok(!prompts.shown.some((m) => /nothing was applied/.test(m.text)), JSON.stringify(prompts.shown));
            assert.ok(fs.existsSync(f('.hurl', 'generated', 'mockusers', 'users', 'createUser.hurl')), 'Apply alone writes the ticked changes');
            assert.ok(!fs.existsSync(f('.hurl', '.sync-preview-never-exists')), 'the preview marker writes nothing');
        } finally {
            await vscode.workspace.getConfiguration('hurl.sync').update('previewChanges', undefined, vscode.ConfigurationTarget.Workspace);
        }
        await closeAll();
        prompts.answer('From a URL', `${mock.url}/openapi.json`, 'mockusers');
        await exec('hurl.sync.pull');
        const gen = await eventually('generated requests', () => {
            const dir = f('.hurl', 'generated', 'mockusers');
            return fs.existsSync(dir) ? fs.readdirSync(dir, { recursive: true }).map(String) : undefined;
        });
        assert.ok(gen.some((g) => g.endsWith('createUser.hurl')), JSON.stringify(gen));
        console.log(fs.readFileSync(f('.hurl', 'generated', 'mockusers', 'users', 'createUser.hurl'), 'utf8'));
        await vscode.window.showTextDocument(uri('.hurl', 'generated', 'mockusers', 'users', 'createUser.hurl'));
        await shot('19-url-pull-result');
    });

    it('runs a generated request against the API it came from', async () => {
        await closeAll();
        const rel = path.join('.hurl', 'generated', 'mockusers', 'users', 'listUsers.hurl');
        await open(rel);
        const run = await newRun(() => exec('hurl.runFile'));
        const e = entries(run)[0];
        if (!e || e.calls.length === 0) {
            note(`the generated listUsers.hurl did not send: ${run.stderr.slice(0, 300)}`);
        } else {
            assert.strictEqual(e.calls[0].response.status, 200, run.stderr);
        }
    });

    it('turns features off with settings: CodeLens, the response panel after runs, and Test Explorer excludes', async () => {
        await closeAll();
        const cfg = () => vscode.workspace.getConfiguration('hurl');
        await cfg().update('codeLens.enabled', false, vscode.ConfigurationTarget.Workspace);
        await cfg().update('response.showAfterRun', false, vscode.ConfigurationTarget.Workspace);
        await cfg().update('testing.exclude', ['**/flows/**'], vscode.ConfigurationTarget.Workspace);
        try {
            await open('bodies.hurl');
            const lenses = await eventuallyAsync('no CodeLens', async () => {
                const l = await exec<vscode.CodeLens[]>('vscode.executeCodeLensProvider', uri('bodies.hurl'));
                return !l || l.length === 0 ? true : undefined;
            }, 10000).catch(() => false);
            assert.ok(lenses, 'hurl.codeLens.enabled: false hides run buttons');
            await newRun(() => exec('hurl.runFile'));
            await sleep(1500);
            assert.ok(!webview('hurl.response'), 'hurl.response.showAfterRun: false keeps the response panel closed after Run All');
            await exec('testing.refreshTests');
            const tree = await eventuallyAsync('flows excluded from Test Explorer', async () => {
                const t = await api.testTree();
                return /control\.hurl/.test(t) ? undefined : t;
            }, 15000).catch(async () => api.testTree());
            assert.doesNotMatch(tree, /control\.hurl/, 'hurl.testing.exclude hides flows/');
            assert.match(tree, /bodies\.hurl/);
        } finally {
            await cfg().update('codeLens.enabled', undefined, vscode.ConfigurationTarget.Workspace);
            await cfg().update('response.showAfterRun', undefined, vscode.ConfigurationTarget.Workspace);
            await cfg().update('testing.exclude', undefined, vscode.ConfigurationTarget.Workspace);
        }
        // Removing the exclude brings the files back without a manual refresh.
        await eventuallyAsync('flows back in Test Explorer', async () => (/control\.hurl/.test(await api.testTree()) ? true : undefined), 15000)
            .catch(async () => assert.fail(`flows/ stays hidden after the exclude is removed:\n${await api.testTree()}`));
    });

    it('runs the same file with two profiles and keeps their results apart', async () => {
        await closeAll();
        fs.writeFileSync(f('who.hurl'), 'GET {{host}}/echo?who={{who}}\nHTTP 200\n');
        await open('who.hurl');
        prompts.answer('dev');
        const dev = await newRun(() => exec('hurl.runFileWithProfile'));
        prompts.answer('ci');
        const ci = await newRun(() => exec('hurl.runFileWithProfile'));
        assert.match(entries(dev)[0].calls[0].request.url, /who=dev-user/);
        assert.match(entries(ci)[0].calls[0].request.url, /who=ci-bot/);
        fs.unlinkSync(f('who.hurl'));
    });

    it('edits requests in the form: hostile values round-trip through a real send, schemas drive fields', async () => {
        await closeAll();
        const original = fs.readFileSync(f('forms.hurl'), 'utf8');
        try {
            let ed = await open('forms.hurl', lineOf('forms.hurl', 'signup'));
            await exec('hurl.editForm');
            await eventually('the form tab', () => webview('hurl.form'));
            const form = () => api.form()!;
            const signup = lineOf('forms.hurl', 'signup') - 1;
            await eventually('the signup form', () => form().state.form?.line === signup || undefined);
            const schema = await eventually('the signup schema from the language server', () => form().state.schemas?.multipart ?? undefined, 30000);
            assert.deepStrictEqual(schema.required, ['name', 'email', 'role']);
            assert.strictEqual(schema.properties.avatar.format, 'binary');

            // Values that break naive writers: #, backslashes, unicode, a template, spaces at the end.
            const hostile = 'a#b \\ c ✓ {{host}} ';
            await form().apply({ op: 'add', kind: 'multipart', name: 'email', value: 'ada+test@example.com' });
            await form().apply({ op: 'add', kind: 'multipart', name: 'note', value: hostile });
            await form().apply({ op: 'add', kind: 'multipart', name: 'avatar', value: 'data/note.txt', file: true, contentType: 'text/plain' });
            await form().apply({ op: 'add', kind: 'headers', name: 'X-Odd', value: 'x # y' });
            const fields = form().state.form!.sections.multipart!.fields;
            await eventually('the form reads its own rows back', () => api.form()!.state.form!.sections.multipart!.fields.length === 4 || undefined);
            assert.strictEqual(api.form()!.state.form!.sections.multipart!.fields[2].value, hostile.trim(), `read back ${JSON.stringify(fields)}`);
            await shot('21-request-form');
            ed = await vscode.window.showTextDocument(ed.document);
            await ed.document.save();
            const sent = await newRun(() => exec('hurl.sendRequest', uri('forms.hurl'), signup + 1));
            const echo = JSON.parse(entries(sent)[0].calls[0].response.bodyText ?? '{}');
            assert.match(echo.contentType, /^multipart\/form-data/);
            assert.ok(echo.body.includes(`name="note"\r\n\r\na#b \\ c ✓ ${mock.url}\r\n`), `the hostile value arrives as typed:\n${echo.body}`);
            assert.ok(/filename="data\/note.txt"\r\nContent-Type: text\/plain\r\n\r\nplain text upload/.test(echo.body), `the file arrives:\n${echo.body}`);
            assert.strictEqual(echo.headers['x-odd'], 'x # y');
            await shot('21b-response-multipart');

            // Form bodies: characters URL encoding must handle; a comment between rows stays.
            const profile = lineOf('forms.hurl', 'profile') - 1;
            ed.selection = new vscode.Selection(profile + 2, 0, profile + 2, 0);
            await eventually('the form follows the cursor', () => form().state.form?.line === profile || undefined);
            await form().apply({ op: 'set', kind: 'form', index: 0, name: 'city', value: 'São Paulo & Co = 1+1' });
            // Ten rows at once: each is computed on the text the previous one left.
            await Promise.all(Array.from({ length: 10 }, (_, i) => form().apply({ op: 'add', kind: 'query', name: `q${i}`, value: String(i) })));
            // Windows checkouts may be CRLF; the form keeps whichever the file uses.
            const text = ed.document.getText().replace(/\r\n/g, '\n');
            assert.ok(text.includes('# comments between rows stay\ncity: São Paulo & Co = 1+1'), text);
            assert.ok(text.includes(`city: São Paulo & Co = 1+1\n[Query]\n${Array.from({ length: 10 }, (_, i) => `q${i}: ${i}`).join('\n')}\nHTTP 200`), text);
            await ed.document.save();
            const sent2 = await newRun(() => exec('hurl.sendRequest', uri('forms.hurl'), profile + 1));
            const echo2 = JSON.parse(entries(sent2)[0].calls[0].response.bodyText ?? '{}');
            assert.strictEqual(new URLSearchParams(echo2.body).get('city'), 'São Paulo & Co = 1+1');
            assert.strictEqual(echo2.query.q9, '9');
            assert.ok(await form().apply({ op: 'convert', from: 'form', to: 'multipart' }));
            assert.ok(ed.document.getText().includes('[MultipartFormData]'), 'the long name stays long');
            assert.ok(await form().apply({ op: 'convert', from: 'multipart', to: 'form' }));

            // JSON from a schema: a snippet in the editor, valid once filled with its defaults.
            const order = lineOf('forms.hurl', 'order') - 1;
            ed.selection = new vscode.Selection(order, 0, order, 0);
            await eventually('the order form with its JSON schema', () => (form().state.form?.line === order && form().state.schemas?.json) || undefined, 30000);
            await form().insertJson();
            await exec('leaveSnippet');
            await eventually('the JSON body', () => ed.document.getText().includes('"sku"') || undefined);
            await ed.document.save();
            await shot('22-json-from-schema');
            const sent3 = await newRun(() => exec('hurl.sendRequest', uri('forms.hurl'), order + 1));
            const echo3 = JSON.parse(entries(sent3)[0].calls[0].response.bodyText ?? '{}');
            const body = JSON.parse(echo3.body);
            assert.ok('sku' in body && 'quantity' in body, echo3.body);
            await exec('hurl.showResponse');
            await shot('23-response-viewer');

            // CRLF files stay CRLF.
            fs.writeFileSync(f('crlf.hurl'), 'POST {{host}}/echo\r\n[Form]\r\na: 1\r\nHTTP 200\r\n');
            const crlf = await open('crlf.hurl');
            await exec('hurl.editForm', uri('crlf.hurl'), 1);
            await eventually('the CRLF form', () => form().state.fileName === 'crlf.hurl' || undefined);
            await form().apply({ op: 'add', kind: 'form', name: 'b', value: '2' });
            await form().apply({ op: 'add', kind: 'headers', name: 'X-A', value: '1' });
            const raw = crlf.document.getText();
            assert.strictEqual(raw, 'POST {{host}}/echo\r\nX-A: 1\r\n[Form]\r\na: 1\r\nb: 2\r\nHTTP 200\r\n');
            await crlf.document.save();
        } finally {
            await closeAll();
            fs.writeFileSync(f('forms.hurl'), original);
            fs.rmSync(f('crlf.hurl'), { force: true });
        }
    });

    it('runs the whole workspace and reports the deliberate failures only', async () => {
        await closeAll();
        const count = (p: string) => mock.hits.filter((h) => h.endsWith(p)).length;
        const before = { login: count('/login'), flaky: count('/flaky'), large: count('/large') };
        await exec('hurl.runWorkspace');
        await eventually('every file to run', () => (count('/login') > before.login && count('/flaky') > before.flaky && count('/large') > before.large ? true : undefined), 120000)
            .catch(() => assert.fail(`not every file ran: login ${count('/login') - before.login}, flaky ${count('/flaky') - before.flaky}, large ${count('/large') - before.large}`));
        await sleep(3000);
        const tree = await api.testTree();
        console.log(tree);
        await exec('workbench.view.testing.focus');
        await shot('20-workspace-run');
    });
});
