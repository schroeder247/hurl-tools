import * as assert from 'assert';
import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import { entryFailed, type RunResult } from '../run';
import { eventually, eventuallyAsync } from './helpers';

/**
 * examples/public-apis opened in VS Code: a workspace with three projects whose hooks talk
 * to real public APIs (TripPin OData, GitLab, npm/PyPI/JSR). Needs the internet, so it runs
 * only with HURL_ITEST_NETWORK=1. Checks what a person sees: no false Problems for
 * variables that hooks set, the Testing tree without helper files, runs with workspace and
 * project hooks, IntelliSense in a project's script, and a breakpoint in a hook.
 *
 * Set HURL_ITEST_SHOTS to a folder to save screenshots.
 */
describe('Scripting against public APIs', function () {
    this.timeout(180000);
    let api: HurlExtensionApi;

    const ws = () => vscode.workspace.workspaceFolders![0].uri.fsPath;
    const f = (...p: string[]) => path.join(ws(), ...p);
    const uri = (...p: string[]) => vscode.Uri.file(f(...p));
    const exec = <T = unknown>(id: string, ...args: unknown[]) => vscode.commands.executeCommand<T>(id, ...args);
    const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
    const open = async (rel: string, line1 = 1) => {
        const ed = await vscode.window.showTextDocument(uri(rel));
        ed.selection = new vscode.Selection(line1 - 1, 0, line1 - 1, 0);
        ed.revealRange(ed.selection, vscode.TextEditorRevealType.InCenter);
        return ed;
    };
    const newRun = async (fn: () => Thenable<unknown> | Promise<unknown>, ms = 120000): Promise<RunResult> => {
        const before = api.lastRun();
        await fn();
        return eventually('a new run', () => (api.lastRun() !== before ? api.lastRun() : undefined), ms);
    };
    const shot = async (name: string, settle = 1500) => {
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

    before(async () => {
        api = (await vscode.extensions.getExtension('schroeder247.hurl')!.activate()) as HurlExtensionApi;
        await api.setSecret(f('odata/crud.hurl'), 'demo_key', 'vscode-demo-key');
    });

    it('shows no "undefined variable" for values that settings-level hooks set', async () => {
        await open('odata/crud.hurl', 7);
        // The file may have no diagnostics at all: wait until the language server has read it
        // (its outline is there), then give its diagnostics a moment to arrive.
        await eventuallyAsync('the language server reading crud.hurl', async () => {
            const symbols = await vscode.commands.executeCommand<unknown[]>('vscode.executeDocumentSymbolProvider', uri('odata/crud.hurl'));
            return symbols?.length ? symbols : undefined;
        });
        await new Promise((r) => setTimeout(r, 1500));
        const diags = vscode.languages.getDiagnostics(uri('odata/crud.hurl'));
        const undefinedVars = diags.filter((d) => /not defined/.test(d.message)).map((d) => `${d.range.start.line + 1}: ${d.message.split('\n')[0]}`);
        assert.deepStrictEqual(undefinedVars, []);
        await shot('pa-01-crud-no-false-problems');
    });

    it('lists every project in Testing, without helper files', async () => {
        const tree = await eventuallyAsync('the Testing tree', async () => {
            const t = await api.testTree();
            return /crud\.hurl/.test(t) && /tags\.hurl/.test(t) && /versions\.hurl/.test(t) ? t : undefined;
        });
        for (const helper of ['_etag.hurl', '_tags-page.hurl', '_npm.hurl', '_pypi.hurl', '_jsr.hurl']) {
            assert.ok(!tree.includes(helper), `${helper} is a helper:\n${tree}`);
        }
        await exec('workbench.view.extension.hurl');
        await shot('pa-02-sidebar');
    });

    it('runs the OData file: workspace and project hooks, an ETag retry, a masked key', async () => {
        await open('odata/crud.hurl');
        const run = await newRun(() => exec('hurl.runFile', uri('odata/crud.hurl')));
        const entries = run.files.flatMap((x) => x.entries);
        assert.strictEqual(entries.length, 5, run.stderr);
        assert.strictEqual(entries[1].retries, 1, 'the PATCH passed after precondition.js retried it');
        const failed = entries.filter(entryFailed);
        assert.deepStrictEqual(failed.map((e) => e.line), [], run.stderr);
        const create = entries[0];
        const sent = JSON.stringify(create.calls[0]?.request.headers ?? []);
        assert.match(sent, /hurl-tools-examples\//, 'identify.js (workspace) set User-Agent');
        assert.match(sent, /X-Request-Id/i, 'identify.js (workspace) set X-Request-Id');
        assert.ok(!JSON.stringify(run).includes('vscode-demo-key'), 'the API key is masked everywhere');
        await shot('pa-03-crud-run');
    });

    it('runs every project from Run Workspace', async () => {
        // Test Explorer runs each project on its own: collect every run while it works.
        const runs = new Set<RunResult>();
        const before = api.lastRun();
        const poll = setInterval(() => {
            const r = api.lastRun();
            if (r && r !== before) {
                runs.add(r);
            }
        }, 50);
        try {
            await exec('hurl.runWorkspace');
            await sleep(500);
        } finally {
            clearInterval(poll);
        }
        const all = [...runs];
        const names = all.flatMap((r) => r.files.map((x) => path.basename(x.filename))).sort();
        const stderr = all.map((r) => r.stderr).join('\n');
        assert.deepStrictEqual(names, ['crud.hurl', 'tags.hurl', 'versions.hurl'], stderr);
        assert.ok(!/not found/.test(stderr), stderr);
        assert.deepStrictEqual(all.map((r) => r.exitCode), all.map(() => 0), stderr);
        await shot('pa-04-workspace-run');
    });

    it('completes the hook API and the last response in a project script', async () => {
        const script = 'odata/.hurl/scripts/check-gone.js';
        const ed = await open(script);
        // Completion right after `steps.create.response.` (last line of the second test).
        const text = ed.document.getText();
        const at = text.indexOf('steps.create.response.') + 'steps.create.response.'.length;
        const pos = ed.document.positionAt(at);
        const labels = await eventuallyAsync('completion on steps.create.response.', async () => {
            const list = await exec<vscode.CompletionList>('vscode.executeCompletionItemProvider', uri(script), pos, '.');
            const l = list?.items.map((i) => (typeof i.label === 'string' ? i.label : i.label.label)) ?? [];
            return l.includes('json') ? l : undefined;
        }, 60000);
        for (const name of ['json', 'status', 'headers', 'text']) {
            assert.ok(labels.includes(name), `${name} in ${labels.join(', ')}`);
        }
        // `steps.` offers the requests of crud.hurl by name.
        const stepsAt = ed.document.positionAt(text.indexOf('steps.create') + 'steps.'.length);
        const steps = await eventuallyAsync('completion on steps.', async () => {
            const list = await exec<vscode.CompletionList>('vscode.executeCompletionItemProvider', uri(script), stepsAt, '.');
            const l = list?.items.map((i) => (typeof i.label === 'string' ? i.label : i.label.label)) ?? [];
            return l.includes('create') ? l : undefined;
        }, 60000);
        assert.ok(steps.includes('rename') && steps.includes('delete'), steps.join(', '));
        const tsErrors = vscode.languages.getDiagnostics(uri(script)).filter((d) => d.severity === vscode.DiagnosticSeverity.Error);
        assert.deepStrictEqual(tsErrors.map((d) => d.message), []);
        ed.selection = new vscode.Selection(pos, pos);
        await exec('editor.action.triggerSuggest');
        await shot('pa-05-script-intellisense', 2500);
        await exec('hideSuggestWidget');
    });

    it('stops at a breakpoint in a project hook while debugging', async function () {
        const script = f('odata/.hurl/scripts/created.js');
        const line = fs.readFileSync(script, 'utf8').split('\n').findIndex((l) => l.startsWith('const person'));
        vscode.debug.addBreakpoints([new vscode.SourceBreakpoint(new vscode.Location(vscode.Uri.file(script), new vscode.Position(line, 0)))]);
        let onHurlStop: (s: vscode.DebugSession) => void = () => undefined;
        let onScriptStop: (s: vscode.DebugSession, threadId: number) => void = () => undefined;
        const hurlStopped = new Promise<vscode.DebugSession>((r) => (onHurlStop = r));
        const scriptStopped = new Promise<[vscode.DebugSession, number]>((r) => (onScriptStop = (s, t) => r([s, t])));
        const tracker = vscode.debug.registerDebugAdapterTrackerFactory('*', {
            createDebugAdapterTracker: (session) => ({
                onDidSendMessage: (m: { type?: string; event?: string; body?: { threadId?: number } }) => {
                    if (m.type === 'event' && m.event === 'stopped') {
                        if (session.type === 'hurl') {
                            onHurlStop(session);
                        } else {
                            onScriptStop(session, m.body?.threadId ?? 0);
                        }
                    }
                }
            })
        });
        try {
            assert.ok(await vscode.debug.startDebugging(vscode.workspace.workspaceFolders![0], { type: 'hurl', request: 'launch', name: 'crud', program: f('odata/crud.hurl'), stopOnEntry: true }));
            const hurl = await hurlStopped;
            const stepped = hurl.customRequest('next', { threadId: 1 });
            const [js, threadId] = await scriptStopped;
            const trace = await js.customRequest('stackTrace', { threadId });
            const top = trace.stackFrames[0];
            assert.ok(String(top.source?.path).endsWith('created.js'), JSON.stringify(top.source));
            assert.strictEqual(top.line, line + 1);
            // The request as sent, with the workspace hook's header.
            const ua = await js.customRequest('evaluate', { expression: 'request.headers.get("User-Agent")', frameId: top.id, context: 'watch' });
            assert.match(String(ua.result), /hurl-tools-examples/);
            await shot('pa-06-hook-breakpoint', 2500);
            await js.customRequest('continue', { threadId });
            await stepped;
        } finally {
            tracker.dispose();
            vscode.debug.removeBreakpoints(vscode.debug.breakpoints);
            await Promise.resolve(vscode.debug.stopDebugging()).catch(() => undefined);
        }
    });
});
