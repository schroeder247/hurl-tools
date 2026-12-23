import * as assert from 'assert';
import * as fs from 'fs';
import * as http from 'http';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import { cookieJarFile } from '../project';
import type { RunResult } from '../run';
import { eventually, eventuallyAsync, within } from './helpers';
import { Prompts, Shown } from './prompts';

/**
 * Runs every command the extension contributes, in a copy of a small Hurl project, the way
 * a person would: from the Command Palette with a file open, or with the argument its
 * menu or view passes. Prompts get scripted answers. Each command must not fail, show no
 * error, ask every question it is expected to ask, and do what it says.
 *
 * A command added to package.json without a case here fails "has a case for every command".
 */

const pkg = JSON.parse(fs.readFileSync(path.resolve(__dirname, '../../package.json'), 'utf8')) as {
    contributes: { commands: { command: string }[]; views: Record<string, { id: string }[]> };
};

interface Case {
    /** What the person does, for the test name. */
    how: string;
    run: () => Promise<void>;
    /** Non-modal warnings or errors this case expects. */
    allowMessages?: RegExp;
}

describe('Every Hurl command', function () {
    this.timeout(90000);
    const prompts = new Prompts();
    let api: HurlExtensionApi;
    let server: http.Server;

    const ws = () => vscode.workspace.workspaceFolders![0].uri.fsPath;
    const f = (...p: string[]) => path.join(ws(), ...p);
    const uri = (...p: string[]) => vscode.Uri.file(f(...p));
    /** File text with LF line endings (Windows checks the fixtures out with CRLF). */
    const lf = (t: string) => t.replace(/\r\n/g, '\n');
    const read = (...p: string[]) => (fs.existsSync(f(...p)) ? lf(fs.readFileSync(f(...p), 'utf8')) : '');
    /** The cookie jar of the selected profile. */
    const jar = () => `.hurl/cache/${cookieJarFile(api.profileFor(f('api.hurl')))}`;
    const exec = <T = unknown>(id: string, ...args: unknown[]) => vscode.commands.executeCommand<T>(id, ...args);
    const clip = () => vscode.env.clipboard.readText();

    /** Opens a file with the cursor on a 1-based line, as before running a palette command. */
    const open = async (rel: string, line1 = 1) => {
        const ed = await vscode.window.showTextDocument(uri(rel));
        ed.selection = new vscode.Selection(line1 - 1, 0, line1 - 1, 0);
        return ed;
    };
    const docText = async (rel: string) => lf((await vscode.workspace.openTextDocument(uri(rel))).getText());
    /** Saves and closes every editor, so no "save changes?" dialog can appear. */
    const closeAll = async () => {
        await exec('workbench.action.files.saveAll');
        await exec('workbench.action.closeAllEditors');
    };
    const tabs = () => vscode.window.tabGroups.all.flatMap((g) => g.tabs);
    const webview = (type: string) => tabs().find((t) => t.input instanceof vscode.TabInputWebview && t.input.viewType.endsWith(type));
    /** Runs `fn` and waits for the extension to record a new run. */
    const newRun = async (fn: () => Thenable<unknown> | Promise<unknown>): Promise<RunResult> => {
        const before = api.lastRun();
        await fn();
        return eventually('a new run', () => (api.lastRun() !== before ? api.lastRun() : undefined));
    };
    const statuses = (run: RunResult) => run.files.flatMap((x) => x.entries.map((e) => e.calls.at(-1)?.response.status));
    const envLayer = () => ({ kind: 'env', root: ws(), file: '.env' });
    /** Recorded runs of api.hurl in .hurl/history/, oldest first. */
    const historyRuns = () => {
        const dir = f('.hurl', 'history', 'api.hurl');
        return fs.existsSync(dir) ? fs.readdirSync(dir).filter((n) => n.endsWith('.json')).sort().map((n) => path.join(dir, n)) : [];
    };
    /** Runs `fn` with `auth` in the project's settings, then puts the file back. */
    const withAuth = async (auth: unknown, fn: () => Promise<void>) => {
        const before = read('.hurl/settings.json');
        fs.writeFileSync(f('.hurl/settings.json'), JSON.stringify({ ...JSON.parse(before), auth }, null, 4));
        try {
            await fn();
        } finally {
            fs.writeFileSync(f('.hurl/settings.json'), before);
        }
    };
    const historyNode = (file: string, pinned = false) => ({ type: 'historyRun', root: ws(), file, source: f('api.hurl'), pinned });
    const pins = () => (JSON.parse(read('.hurl/history/pins.json') || '{"pinned":[]}') as { pinned: string[] }).pinned;
    const active = () => vscode.window.activeTextEditor?.document;
    /** How the quick pick labels a recorded run. */
    const historyStamp = (file: string) => {
        const m = /^(\d{4})(\d\d)(\d\d)T(\d\d)(\d\d)(\d\d)(\d{3})Z/.exec(path.basename(file))!;
        return new Date(`${m[1]}-${m[2]}-${m[3]}T${m[4]}:${m[5]}:${m[6]}.${m[7]}Z`).toLocaleString();
    };

    const cases: [string, Case][] = [
        // Running requests
        ['hurl.runFile', {
            how: 'palette, api.hurl open',
            run: async () => {
                await open('api.hurl');
                const run = await newRun(() => exec('hurl.runFile'));
                assert.deepStrictEqual(statuses(run), [200, 200], run.stderr);
                assert.ok(run.files[0].entries[1].calls[0].request.url.endsWith('id=42'), 'the capture flows into the second request');
            }
        }],
        ['hurl.sendRequest', {
            how: 'palette, cursor in the second request',
            run: async () => {
                await open('api.hurl', 7);
                const run = await newRun(() => exec('hurl.sendRequest'));
                assert.deepStrictEqual(run.files[0].entries.map((e) => e.line), [7]);
            }
        }],
        ['hurl.runToHere', {
            how: 'palette, cursor in the second request',
            run: async () => {
                await open('api.hurl', 7);
                const run = await newRun(() => exec('hurl.runToHere'));
                assert.deepStrictEqual(run.files[0].entries.map((e) => e.line), [2, 7]);
            }
        }],
        ['hurl.rerunLast', {
            how: 'palette, after a line was added above the request',
            run: async () => {
                const ed = await open('api.hurl');
                await ed.edit((e) => e.insert(new vscode.Position(0, 0), '# moved down\n'));
                try {
                    const run = await newRun(() => exec('hurl.rerunLast'));
                    assert.deepStrictEqual(run.files[0].entries.map((e) => e.line), [3, 8]);
                } finally {
                    await ed.edit((e) => e.delete(new vscode.Range(0, 0, 1, 0)));
                    await ed.document.save();
                }
            }
        }],
        ['hurl.runFileWithProfile', {
            how: 'palette, picks "dev"',
            run: async () => {
                await open('api.hurl');
                prompts.answer('dev');
                const run = await newRun(() => exec('hurl.runFileWithProfile'));
                assert.deepStrictEqual(statuses(run), [200, 200], run.stderr);
            }
        }],
        ['hurl.runFileVerbose', {
            how: 'palette, attach.hurl open: runs as a task in the terminal',
            run: async () => {
                await open('attach.hurl');
                const ended = new Promise<number | undefined>((r) => {
                    const sub = vscode.tasks.onDidEndTaskProcess((e) => {
                        sub.dispose();
                        r(e.exitCode);
                    });
                });
                await exec('hurl.runFileVerbose');
                assert.strictEqual(await within(ended, 60000, -1), 0, 'the task exits 0');
            }
        }],
        ['hurl.runFolder', {
            how: 'palette, picks the nested folder',
            run: async () => {
                prompts.answer([uri('nested')]);
                const run = await newRun(() => exec('hurl.runFolder'));
                assert.ok(run.files.some((x) => x.filename.endsWith('more.hurl')), JSON.stringify(run.files.map((x) => x.filename)));
            }
        }],
        ['hurl.runWorkspace', {
            how: 'palette',
            run: async () => {
                const run = await newRun(() => exec('hurl.runWorkspace'));
                assert.ok(run.files.length > 0);
            }
        }],
        ['hurl.debugToHere', {
            how: 'palette, cursor in the second request: stops there',
            run: async () => {
                await open('api.hurl', 7);
                let onStop: () => void = () => undefined;
                const stopped = new Promise<boolean>((r) => (onStop = () => r(true)));
                const tracker = vscode.debug.registerDebugAdapterTrackerFactory('hurl', {
                    createDebugAdapterTracker: () => ({
                        onDidSendMessage: (m: { type?: string; event?: string }) => m.type === 'event' && m.event === 'stopped' && onStop()
                    })
                });
                try {
                    await exec('hurl.debugToHere');
                    assert.ok(await within(stopped, 60000, false), 'the debugger stops before the second request');
                } finally {
                    tracker.dispose();
                    await vscode.debug.stopDebugging();
                }
            }
        }],

        // Responses and copying
        ['hurl.showResponse', {
            how: 'palette, cursor in the first request',
            run: async () => {
                await open('api.hurl', 2);
                await exec('hurl.showResponse');
                await eventually('the response tab', () => webview('hurl.response'));
            }
        }],
        ['hurl.response.copyJsonPath', {
            how: 'response viewer context menu on "id"',
            run: async () => {
                await exec('hurl.response.copyJsonPath', { jsonPath: '$.id', value: '42' });
                assert.strictEqual(await clip(), '$.id');
            }
        }],
        ['hurl.response.copyXPath', {
            how: 'response viewer context menu on an XML attribute',
            run: async () => {
                await exec('hurl.response.copyXPath', { xpath: '/order/@id', value: '"42"' });
                assert.strictEqual(await clip(), '/order/@id');
            }
        }],
        ['hurl.response.saveBody', {
            how: 'response viewer context menu, saves to body.json',
            run: async () => {
                await open('api.hurl', 2);
                await exec('hurl.showResponse');
                await eventually('the response tab', () => webview('hurl.response'));
                prompts.answer([uri('body.json')]);
                await exec('hurl.response.saveBody');
                await eventually('the saved body', () => read('body.json') || undefined);
            }
        }],
        ['hurl.response.openInEditor', {
            how: 'response viewer "Open in Editor" button',
            run: async () => {
                await open('api.hurl', 2);
                await exec('hurl.showResponse');
                await eventually('the response tab', () => webview('hurl.response'));
                await exec('hurl.response.openInEditor');
                const doc = await eventually('a read-only response editor', () => (active()?.uri.scheme === 'hurl-response' ? active() : undefined));
                assert.strictEqual(doc.languageId, 'json', 'the body opens in its own language');
                assert.doesNotThrow(() => JSON.parse(doc.getText()), 'the body alone, pretty-printed');
            }
        }],
        ['hurl.response.copyValue', {
            how: 'response viewer context menu on "name"',
            run: async () => {
                await exec('hurl.response.copyValue', { jsonPath: '$.name', value: '"Ada"' });
                assert.strictEqual(await clip(), 'Ada');
            }
        }],
        ['hurl.response.addAssert', {
            how: 'response viewer context menu on "name"',
            run: async () => {
                await exec('hurl.response.addAssert', { jsonPath: '$.name', value: '"Ada"' });
                assert.match(await docText('api.hurl'), /jsonpath "\$\.name" == "Ada"/);
                await (await vscode.workspace.openTextDocument(uri('api.hurl'))).save();
            }
        }],
        ['hurl.response.captureValue', {
            how: 'response viewer context menu on "name", names it "person"',
            run: async () => {
                prompts.answer('person');
                await exec('hurl.response.captureValue', { jsonPath: '$.name', value: '"Ada"' });
                assert.match(await docText('api.hurl'), /person: jsonpath "\$\.name"/);
                await (await vscode.workspace.openTextDocument(uri('api.hurl'))).save();
            }
        }],
        ['hurl.copyAsCurl', {
            how: 'palette, cursor in the first request',
            run: async () => {
                await vscode.env.clipboard.writeText('');
                await open('api.hurl', 2);
                // A request that hasn't run is sent only after asking.
                prompts.drain();
                prompts.answer('Send and Copy');
                await exec('hurl.copyAsCurl');
                const { shown } = prompts.drain();
                assert.ok(shown.every((p) => !p.modal || /hasn't been sent yet/.test(p.text)), JSON.stringify(shown));
                assert.match(await clip(), /^curl .*\/json/);
                assert.doesNotMatch(await clip(), /--(max-redirs|connect-timeout|max-time) 0\b/, 'no zero-value flags');
            }
        }],
        ['hurl.pasteCurl', {
            how: 'palette, a browser "Copy as cURL" on the clipboard, cursor at the end of api.hurl',
            run: async () => {
                await vscode.env.clipboard.writeText("curl 'https://api.example.com/users' -H 'accept: application/json' --data-raw '{\"name\":\"Ada\"}' --compressed -sS");
                const editor = await open('api.hurl');
                const end = editor.document.lineAt(editor.document.lineCount - 1).range.end;
                editor.selection = new vscode.Selection(end, end);
                try {
                    await exec('hurl.pasteCurl');
                    const text = editor.document.getText();
                    assert.match(text, /\r?\n\r?\nPOST https:\/\/api\.example\.com\/users\r?\naccept: application\/json/);
                    assert.match(text, /compressed: true/);
                } finally {
                    await exec('workbench.action.files.revert');
                }
            }
        }],
        ['hurl.newScratch', {
            how: 'palette, Add menu or New File...',
            run: async () => {
                await exec('hurl.newScratch');
                const doc = vscode.window.activeTextEditor!.document;
                assert.ok(doc.uri.fsPath.endsWith(path.join('.hurl', 'cache', 'scratch.hurl')), doc.uri.fsPath);
                assert.match(doc.getText(), /^GET /m);
            }
        }],
        ['hurl.exportJson', {
            how: 'palette, api.hurl open',
            run: async () => {
                await open('api.hurl');
                await exec('hurl.exportJson');
                const doc = await eventually('a JSON editor', () => {
                    const d = vscode.window.activeTextEditor?.document;
                    return d?.languageId === 'json' && d.isUntitled ? d : undefined;
                });
                const model = JSON.parse(doc.getText());
                assert.strictEqual(model.entries[0].request.method, 'GET');
                assert.match(model.entries[0].request.url, /\{\{host\}\}/);
                await exec('workbench.action.revertAndCloseActiveEditor');
            }
        }],
        ['hurl.exportHtml', {
            how: 'editor context menu, api.hurl open',
            run: async () => {
                await open('api.hurl');
                await exec('hurl.exportHtml');
                const doc = await eventually('an HTML editor', () => {
                    const d = vscode.window.activeTextEditor?.document;
                    return d?.languageId === 'html' && d.isUntitled ? d : undefined;
                });
                assert.match(doc.getText(), /<html[\s\S]*\{\{host\}\}/);
                await exec('workbench.action.revertAndCloseActiveEditor');
            }
        }],
        ['hurl.testing.copyAsCurl', {
            how: 'Test Explorer context menu on the first request',
            run: async () => {
                await vscode.env.clipboard.writeText('');
                await exec('hurl.testing.copyAsCurl', { uri: uri('api.hurl'), range: new vscode.Range(1, 0, 1, 0) });
                assert.match(await clip(), /^curl .*\/json/);
            }
        }],
        ['hurl.testing.showResponse', {
            how: 'Test Explorer context menu on the first request',
            run: async () => {
                await closeAll();
                await exec('hurl.testing.showResponse', { uri: uri('api.hurl'), range: new vscode.Range(1, 0, 1, 0) });
                await eventually('the response tab', () => webview('hurl.response'));
            }
        }],
        ['hurl.responses.openResponse', {
            how: 'Responses view, click a response',
            run: async () => {
                const run = await newRun(() => exec('hurl.sendRequest', uri('api.hurl'), 2));
                await closeAll();
                await exec('hurl.responses.openResponse', { type: 'entry', file: f('api.hurl'), entry: run.files[0].entries[0], run });
                await eventually('the response tab', () => webview('hurl.response'));
            }
        }],
        ['hurl.responses.compare', {
            how: 'Responses view context menu, after sending a request twice',
            run: async () => {
                await exec('hurl.sendRequest', uri('api.hurl'), 2);
                const run = await newRun(() => exec('hurl.sendRequest', uri('api.hurl'), 2));
                await exec('hurl.responses.compare', { type: 'entry', file: f('api.hurl'), entry: run.files[0].entries[0], run });
                const diff = await eventually('a diff tab', () => tabs().find((t) => t.input instanceof vscode.TabInputTextDiff));
                const sides = diff.input as vscode.TabInputTextDiff;
                const firstLine = async (u: vscode.Uri) => (await vscode.workspace.openTextDocument(u)).lineAt(0).text;
                assert.strictEqual(await firstLine(sides.original), await firstLine(sides.modified), 'both sides format the status line alike');
                assert.ok(vscode.window.tabGroups.all.length <= 2, 'the diff opens in the response group, not a new one');
            }
        }],
        ['hurl.responses.openInEditor', {
            how: 'Responses view context menu on a response',
            run: async () => {
                const run = await newRun(() => exec('hurl.sendRequest', uri('api.hurl'), 2));
                await exec('hurl.responses.openInEditor', { type: 'entry', file: f('api.hurl'), entry: run.files[0].entries[0], run });
                const doc = await eventually('a read-only response editor', () => (active()?.uri.scheme === 'hurl-response' ? active() : undefined));
                assert.strictEqual(doc.languageId, 'json');
                // From the Command Palette: the request under the cursor.
                await closeAll();
                await open('api.hurl', 2);
                await exec('hurl.responses.openInEditor');
                await eventually('the response from the palette', () => (active()?.uri.scheme === 'hurl-response' ? active() : undefined));
            }
        }],
        ['hurl.responses.compareWith', {
            how: 'Responses view context menu, picks the earlier run of this session',
            run: async () => {
                await closeAll();
                await exec('hurl.sendRequest', uri('api.hurl'), 2);
                const run = await newRun(() => exec('hurl.sendRequest', uri('api.hurl'), 2));
                prompts.answer('this session');
                await exec('hurl.responses.compareWith', { type: 'entry', file: f('api.hurl'), entry: run.files[0].entries[0], run });
                await eventually('a diff tab', () => tabs().find((t) => t.input instanceof vscode.TabInputTextDiff));
            }
        }],
        ['hurl.responses.compareRuns', {
            how: 'Responses view context menu on a run, picks the run before it',
            run: async () => {
                await closeAll();
                await newRun(() => exec('hurl.runFile', uri('api.hurl')));
                const run = await newRun(() => exec('hurl.runFile', uri('api.hurl')));
                prompts.answer('This session');
                await exec('hurl.responses.compareRuns', { type: 'run', run });
                const diff = await eventually('a diff tab', () => tabs().find((t) => t.input instanceof vscode.TabInputTextDiff));
                const text = (await vscode.workspace.openTextDocument((diff.input as vscode.TabInputTextDiff).modified)).getText();
                assert.match(text, /^### line \d+/m, 'one heading per request');
            }
        }],
        ['hurl.responses.rerun', {
            how: 'Responses view inline button on a run',
            run: async () => {
                const run = await newRun(() => exec('hurl.sendRequest', uri('api.hurl'), 2));
                const again = await newRun(() => exec('hurl.responses.rerun', { type: 'run', run }));
                assert.notStrictEqual(again, run);
            }
        }],
        ['hurl.responses.openFile', {
            how: 'Responses view context menu on a response',
            run: async () => {
                await closeAll();
                const run = await newRun(() => exec('hurl.sendRequest', uri('api.hurl'), 2));
                await exec('hurl.responses.openFile', { type: 'entry', file: f('api.hurl'), entry: run.files[0].entries[0], run });
                const ed = await eventually('api.hurl', () => (path.basename(active()?.uri.fsPath ?? '') === 'api.hurl' ? vscode.window.activeTextEditor : undefined));
                assert.strictEqual(ed.selection.active.line, run.files[0].entries[0].line - 1);
            }
        }],
        ['hurl.responses.pin', {
            how: 'Responses view, pin a run in Run history',
            run: async () => {
                const runs = await eventually('recorded runs', () => (historyRuns().length >= 2 ? historyRuns() : undefined));
                await exec('hurl.responses.pin', historyNode(runs[0]));
                assert.deepStrictEqual(pins(), ['api.hurl/' + path.basename(runs[0])]);
            }
        }],
        ['hurl.responses.openTrace', {
            how: 'Responses view, open the trace of a history run; then from the Command Palette',
            run: async () => {
                const runs = await eventually('recorded runs with traces', () => {
                    const r = historyRuns().filter((p) => fs.existsSync(p.replace(/\.json$/, '.trace.jsonl')));
                    return r.length ? r : undefined;
                });
                await exec('hurl.responses.openTrace', historyNode(runs[0]));
                const shown = await eventually('the trace in an editor', () => (active()?.uri.fsPath.endsWith('.trace.jsonl') ? active() : undefined));
                const first = JSON.parse(shown.getText().split('\n')[0]);
                assert.strictEqual(first.kind, 'run.start');
                await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
                await open('api.hurl', 2);
                prompts.answer(historyStamp(runs[0]));
                await exec('hurl.responses.openTrace');
                await eventually('the trace from the palette', () => (active()?.uri.fsPath.endsWith('.trace.jsonl') ? true : undefined));
            }
        }],
        ['hurl.responses.openLog', {
            how: 'Responses view, show the log of a history run; then of a response, and from the Command Palette',
            run: async () => {
                const runs = await eventually('recorded runs with logs', () => {
                    const r = historyRuns().filter((p) => fs.existsSync(p.replace(/\.json$/, '.log.jsonl')));
                    return r.length ? r : undefined;
                });
                await closeAll();
                await exec('hurl.responses.openLog', historyNode(runs[0]));
                await eventually('the response tab', () => webview('hurl.response'));
                const run = await newRun(() => exec('hurl.sendRequest', uri('api.hurl'), 2));
                await closeAll();
                await exec('hurl.responses.openLog', { type: 'entry', file: f('api.hurl'), entry: run.files[0].entries[0], run });
                await eventually('the response tab again', () => webview('hurl.response'));
                await closeAll();
                await open('api.hurl', 2);
                await exec('hurl.responses.openLog');
                await eventually('the log from the palette', () => webview('hurl.response'));
                const log = run.files[0].log;
                assert.strictEqual(log?.steps.length, 1);
                assert.strictEqual(log.steps[0].sent.find((p) => p.part === 'url')?.op, 'written');
                await closeAll();
            }
        }],
        ['hurl.responses.unpin', {
            how: 'Responses view, unpin it; then pin and unpin from the Command Palette',
            run: async () => {
                const first = historyRuns()[0];
                await exec('hurl.responses.unpin', historyNode(first, true));
                assert.deepStrictEqual(pins(), []);
                // Labels are to the second, so several runs can share one: any of them will do.
                await open('api.hurl', 2);
                prompts.answer(historyStamp(first));
                await exec('hurl.responses.pin');
                assert.strictEqual(pins().length, 1, 'one run pinned from the palette');
                prompts.answer(historyStamp(path.join(path.dirname(first), path.basename(pins()[0]))));
                await exec('hurl.responses.unpin');
                assert.deepStrictEqual(pins(), []);
            }
        }],
        ['hurl.responses.delete', {
            how: 'Responses view context menu on a history run, confirms',
            run: async () => {
                const last = historyRuns().at(-1)!;
                prompts.answer('Delete');
                await exec('hurl.responses.delete', historyNode(last));
                assert.ok(!fs.existsSync(last), 'the run is gone');
            }
        }],
        ['hurl.responses.clearHistory', {
            how: 'Responses view title menu, keeps the pinned run',
            run: async () => {
                const keep = historyRuns()[0];
                await exec('hurl.responses.pin', historyNode(keep));
                prompts.answer('Delete');
                await exec('hurl.responses.clearHistory');
                assert.deepStrictEqual(historyRuns(), [keep]);
                const bodies = f('.hurl', 'history', 'bodies');
                const kept = read(path.relative(ws(), keep));
                for (const b of fs.existsSync(bodies) ? fs.readdirSync(bodies) : []) {
                    assert.ok(kept.includes(b.replace(/\.json$/, '')), `${b} is still used`);
                }
            }
        }],
        ['hurl.responses.clearSession', {
            how: 'Responses view title menu',
            run: async () => {
                await exec('hurl.responses.clearSession');
            }
        }],
        ['hurl.responses.clearCache', {
            how: 'Responses view title menu, confirms',
            run: async () => {
                assert.ok(fs.existsSync(f('.hurl/cache')), 'runs wrote a cache');
                prompts.answer('Delete');
                await exec('hurl.responses.clearCache');
                const left = fs.readdirSync(f('.hurl/cache'), { recursive: true }).map(String).filter((n) => n.endsWith('.hurl.json'));
                assert.deepStrictEqual(left, []);
            }
        }],

        // Views of a file
        ['hurl.showPipeline', {
            how: 'palette, api.hurl open',
            run: async () => {
                await open('api.hurl');
                await exec('hurl.showPipeline');
                await eventually('the pipeline tab', () => webview('hurl.pipeline'));
                assert.ok(vscode.window.tabGroups.all.length <= 2, 'Hurl panels share one group beside the editor');
            }
        }],
        ['hurl.editForm', {
            how: 'palette, cursor in the second request: the form edits the text, and the text the form',
            run: async () => {
                let ed = await open('api.hurl');
                // Earlier cases may have added lines: find the requests by their text.
                const lineOf = (prefix: string) => ed.document.getText().split(/\r?\n/).findIndex((l) => l.startsWith(prefix));
                const second = lineOf('GET {{host}}/hello');
                const first = lineOf('GET {{host}}/json');
                ed.selection = new vscode.Selection(second, 0, second, 0);
                await exec('hurl.editForm');
                await eventually('the form tab', () => webview('hurl.form'));
                assert.ok(vscode.window.tabGroups.all.length <= 2, 'the form joins the Hurl panels\' group beside the editor');
                const form = () => api.form()!;
                await eventually('the form of the second request', () => form().state.form?.line === second || undefined);
                assert.ok(await form().apply({ op: 'add', kind: 'query', name: 'page', value: '2 # not a comment' }));
                assert.ok(await form().apply({ op: 'add', kind: 'headers', name: 'X-Trace', value: '{{id}}' }));
                const text = ed.document.getText().replace(/\r\n/g, '\n');
                assert.match(text, /GET \{\{host\}\}\/hello\?id=\{\{id\}\}\nX-Trace: \{\{id\}\}\n\[Query\]\npage: 2 \\# not a comment\n/);
                // Typing in the file shows in the form.
                ed = await vscode.window.showTextDocument(ed.document);
                const page = second + 3;
                await ed.edit((e) => e.replace(new vscode.Range(page, 0, page, ed.document.lineAt(page).text.length), 'page: 3'));
                await eventually('the form follows the text', () => form().state.form?.sections.query?.fields[0]?.value === '3' || undefined);
                assert.ok(await form().apply({ op: 'remove', kind: 'query', index: 0 }));
                assert.ok(!ed.document.getText().includes('[Query]'), 'the last row takes its section header along');
                // The form follows the cursor to another request.
                ed.selection = new vscode.Selection(first + 1, 0, first + 1, 0);
                await eventually('the form of the first request', () => form().state.form?.line === first || undefined);
                await vscode.commands.executeCommand('workbench.action.files.revert');
            }
        }],
        ['hurl.copyPipelineMermaid', {
            how: 'palette, api.hurl open',
            run: async () => {
                await open('api.hurl');
                await exec('hurl.copyPipelineMermaid');
                assert.match(await clip(), /^```mermaid\n/);
                assert.match(await clip(), /in_host\(\["host · \.env"\]\)/, 'inputs say where they are defined');
                assert.match(await clip(), /subgraph lvl\d+\["project /, 'levels are subgraphs');
            }
        }],
        ['hurl.pipeline.openInEditor', {
            how: 'pipeline right-click on a step (path and line)',
            run: async () => {
                const file = (await open('api.hurl')).document.uri.fsPath;
                await closeAll();
                await exec('hurl.pipeline.openInEditor', { path: file, line: 0 });
                await eventually('api.hurl open', () => vscode.window.activeTextEditor?.document.uri.fsPath === file || undefined);
                assert.strictEqual(vscode.window.activeTextEditor!.selection.active.line, 0);
            }
        }],
        ['hurl.pipeline.revealInExplorer', {
            how: 'pipeline right-click on a box (path)',
            run: async () => {
                const file = (await open('api.hurl')).document.uri.fsPath;
                await exec('hurl.pipeline.revealInExplorer', { path: file });
            }
        }],
        ['hurl.openAsNotebook', {
            how: 'palette, api.hurl open',
            run: async () => {
                await open('api.hurl');
                await exec('hurl.openAsNotebook');
                const nb = await eventually('the notebook', () => vscode.window.activeNotebookEditor?.notebook);
                assert.strictEqual(nb.notebookType, 'hurl-notebook');
                assert.strictEqual(nb.cellCount, 2);
                await exec('workbench.action.closeActiveEditor');
            }
        }],
        ['hurl.formatFile', {
            how: 'palette, messy.hurl open',
            run: async () => {
                await open('messy.hurl');
                await eventuallyAsync('the file to be formatted', async () => {
                    await exec('hurl.formatFile');
                    return (await docText('messy.hurl')) === 'GET {{host}}/hello\nHTTP 200\n' ? true : undefined;
                });
                await vscode.window.activeTextEditor!.document.save();
            }
        }],
        ['hurl.restartLsp', {
            how: 'palette, after a failed start: formatting works again afterwards',
            allowMessages: /failed to start|couldn't create connection to server/,
            run: async () => {
                // A wrong server path makes the start fail; fixing it and restarting must recover.
                const cfg = vscode.workspace.getConfiguration('hurl.server');
                await cfg.update('path', path.join(ws(), 'no-such-hurl-tools'), vscode.ConfigurationTarget.Workspace);
                await exec('hurl.restartLsp');
                assert.ok(prompts.shown.some((m) => m.kind === 'error' && /failed to start/.test(m.text)), 'the failed start is reported');
                await cfg.update('path', undefined, vscode.ConfigurationTarget.Workspace);
                await exec('hurl.restartLsp');
                const ed = await open('messy.hurl');
                await ed.edit((e) => e.replace(new vscode.Range(0, 0, ed.document.lineCount, 0), 'GET   {{host}}/hello\nHTTP   200\n'));
                await eventuallyAsync('the restarted server to format', async () => {
                    await exec('hurl.formatFile');
                    return lf(ed.document.getText()) === 'GET {{host}}/hello\nHTTP 200\n' ? true : undefined;
                });
                await ed.document.save();
            }
        }],

        // Project and sidebar
        ['hurl.refreshRequests', { how: 'Requests view title', run: async () => { await exec('hurl.refreshRequests'); } }],
        ['hurl.showLog', { how: 'palette', run: async () => { await exec('hurl.showLog'); } }],
        ['hurl.gettingStarted', { how: 'palette', run: async () => { await exec('hurl.gettingStarted'); } }],
        ['hurl.newRequest', {
            how: 'palette, names it "created"',
            run: async () => {
                prompts.answer('created');
                await exec('hurl.newRequest');
                assert.ok(fs.existsSync(f('created.hurl')));
                assert.strictEqual(vscode.window.activeTextEditor?.document.uri.fsPath, f('created.hurl'));
            }
        }],
        // Auth. Each case sets "auth" in settings for itself and puts the file back after.
        ['hurl.auth.configure', {
            how: 'palette, Bearer token for every profile, token in the keychain',
            run: async () => {
                const before = read('.hurl/settings.json');
                try {
                    await open('api.hurl');
                    prompts.answer('Bearer token', 'Every profile', 'tok-123');
                    await exec('hurl.auth.configure');
                    const auth = JSON.parse(read('.hurl/settings.json')).auth;
                    assert.strictEqual(auth.method, 'bearer');
                    assert.match(auth.token.secret, /^auth_token/);
                    assert.ok((await api.secretNames(f('api.hurl'))).includes(auth.token.secret));
                    assert.ok(!read('.hurl/settings.json').includes('tok-123'), 'the token stays out of settings.json');
                    // Leave the keychain as it was for the secret cases below.
                    prompts.answer([auth.token.secret]);
                    await exec('hurl.removeSecret');
                    assert.ok(!(await api.secretNames(f('api.hurl'))).includes(auth.token.secret));
                } finally {
                    fs.writeFileSync(f('.hurl/settings.json'), before);
                }
            }
        }],
        ['hurl.auth.signIn', {
            how: 'palette, a JWT project: checks the credentials resolve',
            run: async () => withAuth({ method: 'jwt', secret: 'k', claims: { sub: 'ada' } }, async () => {
                await open('api.hurl');
                await exec('hurl.auth.signIn');
            })
        }],
        ['hurl.auth.refresh', {
            how: 'palette, a project without auth offers Configure Auth',
            run: async () => {
                await open('api.hurl');
                await exec('hurl.auth.refresh');
            }
        }],
        ['hurl.auth.showClaims', {
            how: 'palette, a JWT project: opens the decoded claims, never the token',
            run: async () => withAuth({ method: 'jwt', secret: 'k', claims: { sub: 'ada' } }, async () => {
                await open('api.hurl');
                await exec('hurl.auth.showClaims');
                const doc = await eventually('the claims document', () => active()?.languageId === 'jsonc' ? active() : undefined);
                const text = doc.getText();
                assert.ok(text.includes('"sub": "ada"'), text);
                assert.ok(!/eyJ[\w-]+\.eyJ/.test(text), 'shows claims, not the token');
                await closeAll();
            })
        }],
        ['hurl.auth.signOut', {
            how: 'Auth node in the sidebar, a bearer project (no token to clear)',
            run: async () => withAuth({ method: 'bearer', token: 'x' }, async () => {
                await exec('hurl.auth.signOut', { type: 'auth', root: ws() });
            })
        }],
        ['hurl.selectProfile', {
            how: 'status bar or palette, picks "dev"; hovers then show dev\'s values',
            run: async () => {
                // `who` is set by the dev profile only: before dev is picked, the hover says so.
                fs.writeFileSync(f('profile-hover.hurl'), 'GET {{host}}/x\nX-Who: {{who}}\nHTTP 200\n');
                const at = new vscode.Position(1, 10);
                const hoverText = async () => {
                    const h = await exec<vscode.Hover[]>('vscode.executeHoverProvider', uri('profile-hover.hurl'), at);
                    return (h ?? []).flatMap((x) => x.contents.map((c) => (typeof c === 'string' ? c : c.value))).join('\n');
                };
                try {
                    await open('profile-hover.hurl');
                    await eventuallyAsync('a hover naming dev as not selected', async () => ((await hoverText()).includes('dev (not selected)') ? true : undefined));
                    await open('api.hurl');
                    prompts.answer('dev');
                    await exec('hurl.selectProfile');
                    assert.strictEqual(api.profileFor(f('api.hurl')), 'dev');
                    await eventuallyAsync('a hover with dev selected', async () => {
                        const t = await hoverText();
                        return t.includes('profile: dev') && !t.includes('not selected') ? true : undefined;
                    });
                } finally {
                    await closeAll();
                    fs.rmSync(f('profile-hover.hurl'), { force: true });
                }
            }
        }],
        ['hurl.setSecret', {
            how: 'palette, a new secret "token"',
            run: async () => {
                await open('api.hurl');
                prompts.answer('token', 's3cret');
                await exec('hurl.setSecret');
                const asked = JSON.stringify(prompts.shown);
                assert.deepStrictEqual(await api.secretNames(f('api.hurl')), ['token'], `stored secrets; it asked ${asked}`);
                // The name is recorded, so {{token}} is not "used but not defined"; the value is not.
                assert.ok(JSON.parse(read('.hurl/settings.json')).variables.requiredSecrets.includes('token'));
                assert.ok(!read('.hurl/settings.json').includes('s3cret'));
            }
        }],
        ['hurl.removeSecret', {
            how: 'palette, picks "token"',
            run: async () => {
                await open('api.hurl');
                prompts.answer(['token']);
                await exec('hurl.removeSecret');
                assert.deepStrictEqual(await api.secretNames(f('api.hurl')), []);
            }
        }],
        ['hurl.addHook', {
            how: 'palette, cursor in attach.hurl: a new after hook',
            run: async () => {
                await open('attach.hurl', 1);
                prompts.answer('After the response', 'New script');
                await exec('hurl.addHook');
                assert.ok(fs.existsSync(f('.hurl/scripts/attach-1.after.js')));
                // A plain script: nothing to export, ready to run.
                assert.doesNotMatch(read('.hurl/scripts/attach-1.after.js'), /export/);
                const doc = await vscode.workspace.openTextDocument(uri('attach.hurl'));
                assert.match(lf(doc.getText()), /^# @after attach-1\.after\.js\n/);
                await doc.save();
            }
        }],
        ['hurl.var.add', {
            how: 'palette: picks .env, adds added=one',
            run: async () => {
                prompts.answer('.env', 'added', 'one');
                await exec('hurl.var.add');
                assert.match(read('.hurl/.env'), /^added=one$/m);
            }
        }],
        ['hurl.var.edit', {
            how: 'Variables view, click "added"',
            run: async () => {
                prompts.answer('two');
                await exec('hurl.var.edit', { type: 'var', layer: envLayer(), name: 'added', value: 'one' });
                assert.match(read('.hurl/.env'), /^added=two$/m);
            }
        }],
        ['hurl.var.rename', {
            how: 'Variables view context menu',
            run: async () => {
                prompts.answer('renamed');
                await exec('hurl.var.rename', { type: 'var', layer: envLayer(), name: 'added', value: 'two' });
                assert.match(read('.hurl/.env'), /^renamed=two$/m);
                assert.doesNotMatch(read('.hurl/.env'), /^added=/m);
            }
        }],
        ['hurl.var.copyReference', {
            how: 'Variables view context menu',
            run: async () => {
                await exec('hurl.var.copyReference', { type: 'var', layer: envLayer(), name: 'renamed', value: 'two' });
                assert.strictEqual(await clip(), '{{renamed}}');
            }
        }],
        ['hurl.var.openFile', {
            how: 'Variables view context menu',
            run: async () => {
                await exec('hurl.var.openFile', { type: 'var', layer: envLayer(), name: 'renamed', value: 'two' });
                assert.strictEqual(vscode.window.activeTextEditor?.document.uri.fsPath, f('.hurl/.env'));
            }
        }],
        ['hurl.var.delete', {
            how: 'Variables view context menu, confirms',
            run: async () => {
                prompts.answer('Delete');
                await exec('hurl.var.delete', { type: 'var', layer: envLayer(), name: 'renamed', value: 'two' });
                assert.doesNotMatch(read('.hurl/.env'), /^renamed=/m);
                assert.match(read('.hurl/.env'), /^host=/m);
            }
        }],
        ['hurl.var.clearCache', {
            how: 'Variables view, captured values context menu',
            run: async () => {
                fs.writeFileSync(f('.hurl/.env.cache'), 'id=42\n');
                await exec('hurl.var.clearCache', { type: 'layer', layer: { kind: 'cache', root: ws(), file: '.env.cache' } });
                assert.ok(!fs.existsSync(f('.hurl/.env.cache')));
            }
        }],
        ['hurl.vars.refresh', { how: 'Variables view title', run: async () => { await exec('hurl.vars.refresh'); } }],
        ['hurl.cookies.show', {
            how: 'palette',
            run: async () => {
                await exec('hurl.cookies.show');
            }
        }],
        ['hurl.cookies.add', {
            how: 'Add menu, typing each part; then on a domain in the Cookies view',
            run: async () => {
                await open('api.hurl');
                prompts.answer('shop.test', 'sid', 'a=b "c" é');
                await exec('hurl.cookies.add');
                assert.match(read(jar()), /^shop\.test\tFALSE\t\/\tFALSE\t0\tsid\ta=b "c" é$/m);
                prompts.answer('--theme', '');
                await exec('hurl.cookies.add', { type: 'domain', root: ws(), domain: 'shop.test', cookies: [] });
                assert.match(read(jar()), /\t--theme\t$/m);
            }
        }],
        ['hurl.cookies.edit', {
            how: 'palette, picking the cookie',
            run: async () => {
                await open('api.hurl');
                prompts.answer('sid', '-new');
                await exec('hurl.cookies.edit');
                assert.match(read(jar()), /\tsid\t-new$/m);
            }
        }],
        ['hurl.cookies.copyValue', {
            how: 'palette, picking the cookie',
            run: async () => {
                await open('api.hurl');
                prompts.answer('sid');
                await exec('hurl.cookies.copyValue');
                assert.strictEqual(await clip(), '-new');
            }
        }],
        ['hurl.cookies.openSource', {
            how: 'click a cookie that a response set',
            run: async () => {
                await exec('hurl.cookies.openSource', { type: 'cookie', root: ws(), cookie: { domain: 'x', path: '/', name: 'x', value: '', expires: 0, by: { kind: 'response', from: 'api.hurl#1' } } });
                assert.strictEqual(vscode.window.activeTextEditor?.document.uri.fsPath, f('api.hurl'));
            }
        }],
        ['hurl.cookies.refresh', {
            how: 'Cookies view title',
            run: async () => {
                await exec('hurl.cookies.refresh');
            }
        }],
        ['hurl.cookies.delete', {
            how: 'palette, picking the cookie',
            run: async () => {
                await open('api.hurl');
                prompts.answer('--theme');
                await exec('hurl.cookies.delete');
                assert.ok(!read(jar()).includes('--theme'));
            }
        }],
        ['hurl.cookies.clear', {
            how: 'Cookies view title, then Delete',
            run: async () => {
                await open('api.hurl');
                prompts.answer('Delete');
                await exec('hurl.cookies.clear');
                assert.ok(!read(jar()).includes('sid'));
            }
        }],
        ['hurl.vars.openEditor', {
            how: 'palette, api.hurl open: an edit in the page lands in the .env the value is in',
            run: async () => {
                await open('api.hurl');
                await exec('hurl.vars.openEditor');
                await eventually('the variables tab', () => webview('hurl.variablesEditor'));
                const host = () => api.variables()?.state?.groups.flatMap((g) => g.rows).find((r) => r.name === 'host');
                const row = await eventually('host in the page', host);
                await api.variables()!.send({ type: 'set', id: row.id, value: `${row.value}/x` });
                assert.strictEqual(host()!.value, `${row.value}/x`);
                await api.variables()!.send({ type: 'undo' });
                assert.strictEqual(host()!.value, row.value);
            }
        }],
        ['hurl.openSettings', {
            how: 'palette, api.hurl open: a change in the page lands in settings.json, and Undo takes it back',
            run: async () => {
                await open('api.hurl');
                await exec('hurl.openSettings');
                await eventually('the settings tab', () => webview('hurl.settingsEditor'));
                const setting = () => api.settings()?.state?.settings.find((s) => s.key === 'run.repeat');
                await eventually('run.repeat in the page', setting);
                const before = lf(fs.readFileSync(f('.hurl/settings.json'), 'utf8'));
                await api.settings()!.send({ type: 'set', key: 'run.repeat', place: '0:', value: 3 });
                assert.strictEqual(setting()!.value, 3);
                assert.match(fs.readFileSync(f('.hurl/settings.json'), 'utf8'), /"repeat": 3/);
                await api.settings()!.send({ type: 'undo' });
                assert.strictEqual(lf(fs.readFileSync(f('.hurl/settings.json'), 'utf8')), before);
            }
        }],
        ['hurl.vars.showLevels', {
            how: 'palette from a nested project; opens the workspace level\'s settings',
            run: async () => {
                fs.mkdirSync(f('levels', '.hurl'), { recursive: true });
                fs.writeFileSync(f('levels', '.hurl', '.env'), 'host=http://nested\n');
                fs.writeFileSync(f('levels', 'a.hurl'), 'GET {{host}}/x\n');
                try {
                    await open('levels/a.hurl');
                    // The workspace level is the test workspace's own folder.
                    prompts.answer(path.basename(ws()));
                    await exec('hurl.vars.showLevels');
                    const shown = prompts.shown.filter((p) => p.kind === 'quickPick').pop();
                    assert.match(shown?.text ?? '', /levels/);
                    await eventually('the workspace settings', () => (active()?.uri.fsPath === f('.hurl', 'settings.json') ? true : undefined));
                    // Testing shows the workspace level with the nested project under it.
                    await exec('testing.refreshTests');
                    const tree = await eventuallyAsync('the workspace node in Testing', async () => {
                        const t = await api.testTree();
                        return /^\S.* \(workspace\)/m.test(t) && /^ {2}levels\b/m.test(t) ? t : undefined;
                    });
                    assert.match(tree, /^ {4}a\.hurl/m, 'the file sits under the project, under the workspace');
                } finally {
                    await closeAll();
                    // Windows: a watcher can still hold the folder for a moment (EPERM).
                    fs.rmSync(f('levels'), { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
                }
            }
        }],
        ['hurl.profile.add', {
            how: 'palette, names it "qa"',
            run: async () => {
                prompts.answer('qa');
                await exec('hurl.profile.add');
                assert.ok('qa' in JSON.parse(read('.hurl/settings.json')).profiles);
            }
        }],
        ['hurl.profile.rename', {
            how: 'Variables view context menu, "qa" to "staging"',
            run: async () => {
                fs.writeFileSync(f('.hurl/.env.cache.qa'), 'token=1\n');
                fs.mkdirSync(f('.hurl/cache'), { recursive: true });
                fs.writeFileSync(f('.hurl/cache/cookies.qa.txt'), 'qa.test\tFALSE\t/\tFALSE\t0\tsid\t1\n');
                prompts.answer('staging');
                await exec('hurl.profile.rename', { type: 'profile', root: ws(), name: 'qa' });
                const profiles = JSON.parse(read('.hurl/settings.json')).profiles;
                assert.deepStrictEqual(Object.keys(profiles).sort(), ['dev', 'staging']);
                assert.ok(!fs.existsSync(f('.hurl/.env.cache.qa')));
                assert.strictEqual(read('.hurl/.env.cache.staging'), 'token=1\n', 'its captures keep their values');
                assert.match(read('.hurl/cache/cookies.staging.txt'), /^qa\.test/, 'and its cookies');
            }
        }],
        ['hurl.profile.use', {
            how: 'Variables view context menu on "staging"',
            run: async () => {
                await exec('hurl.profile.use', { type: 'profile', root: ws(), name: 'staging' });
                assert.strictEqual(api.profileFor(f('api.hurl')), 'staging');
            }
        }],
        ['hurl.profile.delete', {
            how: 'Variables view context menu on the active profile, confirms',
            run: async () => {
                prompts.answer('Delete');
                await exec('hurl.profile.delete', { type: 'profile', root: ws(), name: 'staging' });
                assert.deepStrictEqual(Object.keys(JSON.parse(read('.hurl/settings.json')).profiles), ['dev']);
                assert.strictEqual(api.profileFor(f('api.hurl')), undefined);
                assert.ok(!fs.existsSync(f('.hurl/.env.cache.staging')), 'its captured tokens go too');
                assert.ok(!fs.existsSync(f('.hurl/cache/cookies.staging.txt')), 'and its cookies');
            }
        }],
        ['hurl.script.new', {
            how: 'palette: an after hook named "check" (.js added)',
            run: async () => {
                prompts.answer('after', 'check');
                await exec('hurl.script.new');
                // A plain after script: no export, it checks the response.
                assert.match(read('.hurl/scripts/check.js'), /^test\("responds with 2xx"/m);
                assert.doesNotMatch(read('.hurl/scripts/check.js'), /export/);
            }
        }],
        ['hurl.script.attach', {
            how: 'Scripts view context menu: attach check.js to messy.hurl',
            run: async () => {
                prompts.answer('messy.hurl:1');
                await exec('hurl.script.attach', { type: 'script', root: ws(), file: f('.hurl/scripts/check.js') });
                assert.match(read('messy.hurl'), /^# @after check\.js\nGET /);
            }
        }],
        ['hurl.script.delete', {
            how: 'Scripts view context menu, confirms',
            run: async () => {
                prompts.answer('Delete');
                await exec('hurl.script.delete', { type: 'script', root: ws(), file: f('.hurl/scripts/check.js') });
                assert.ok(!fs.existsSync(f('.hurl/scripts/check.js')));
            }
        }],
        // API description sync
        ['hurl.sync.pull', {
            how: 'palette: the OpenAPI file found in the workspace, named "pets", into a project whose {{host}} is another server',
            run: async () => {
                prompts.answer('petstore.openapi.yaml', 'pets');
                assert.strictEqual(await exec('hurl.sync.pull'), true);
                // {{host}} already points at this project's own server: the API gets {{pets_host}}.
                assert.match(read('.hurl/generated/pets/pets/listPets.hurl'), /^GET \{\{pets_host\}\}\/pets$/m);
                assert.match(read('.hurl/generated/pets/pets/getPet.hurl'), /\{\{pets_host\}\}\/pets\/\{\{id\}\}/);
                const settings = JSON.parse(read('.hurl/settings.json'));
                assert.deepStrictEqual(settings.sync.sources, [{ name: 'pets', from: 'petstore.openapi.yaml', hostVariable: 'pets_host' }]);
                assert.ok(prompts.shown.some((m) => /\{\{pets_host\}\}/.test(m.text)), 'offers to set {{pets_host}}');
                assert.ok(settings.profiles.dev, 'the rest of settings.json is kept');
                const ops = JSON.parse(read('.hurl/schemas/operations.json'));
                assert.deepStrictEqual(ops.operations.map((o: { id: string }) => o.id).sort(), ['getPet', 'listPets']);
                assert.ok(fs.existsSync(f('.hurl/sync.lock')));
            }
        }],
        ['hurl.sync.run', {
            how: 'palette after an upstream change to an edited request, then "Keep My Version"',
            run: async () => {
                const list = '.hurl/generated/pets/pets/listPets.hurl';
                fs.writeFileSync(f(list), read(list) + '# my note\n');
                fs.writeFileSync(f('petstore.openapi.yaml'), read('petstore.openapi.yaml')
                    .replace('summary: List pets', 'summary: List all pets')
                    .replace('components:', '  /health:\n    get:\n      operationId: health\n      responses:\n        \'204\': { description: Up }\ncomponents:'));
                assert.strictEqual(await exec('hurl.sync.run'), true);
                assert.match(read('.hurl/generated/pets/default/health.hurl'), /GET \{\{pets_host\}\}\/health/);
                assert.match(read(list), /# my note/, 'the edited request is kept');
                const diag = await eventually('a changed-upstream problem', () =>
                    vscode.languages.getDiagnostics(uri(list)).find((d) => d.code === 'changed-upstream'));
                // Code actions need the document open (VS Code has no model for it otherwise).
                await vscode.window.showTextDocument(uri(list));
                const actions = await exec<vscode.CodeAction[]>('vscode.executeCodeActionProvider', uri(list), diag.range);
                const titles = actions.map((a) => a.title);
                for (const want of ['Take Upstream Version', 'Keep My Version', 'Compare with Upstream']) {
                    assert.ok(titles.includes(want), JSON.stringify(titles));
                }
                const keep = actions.find((a) => a.title === 'Keep My Version')!.command!;
                assert.strictEqual(await exec(keep.command, ...(keep.arguments ?? [])), true);
                await eventually('the problem to clear', () =>
                    vscode.languages.getDiagnostics(uri(list)).some((d) => d.source === 'Hurl sync') ? undefined : true);
                assert.match(read(list), /# my note/);
            }
        }],
        ['hurl.checkConfig', {
            how: 'palette, after a typo in settings.json and a repeated .env variable; then the "Change to" quick fix',
            run: async () => {
                const settings = read('.hurl/settings.json');
                const env = fs.existsSync(f('.hurl/.env')) ? read('.hurl/.env') : undefined;
                try {
                    fs.writeFileSync(f('.hurl/settings.json'), settings.replace(/^\{/, '{\n  "htpp": { "insecure": true },'));
                    fs.writeFileSync(f('.hurl/.env'), (env ?? '') + '\ndup=1\ndup=2\n');
                    assert.ok((await exec<number>('hurl.checkConfig')) > 0, 'problems found');
                    await eventually('the repeated variable flagged', () =>
                        vscode.languages.getDiagnostics(uri('.hurl/.env')).find((d) => d.code === 'env-duplicate' && d.source === 'Hurl config'));
                    const doc = await vscode.workspace.openTextDocument(uri('.hurl/settings.json'));
                    await vscode.window.showTextDocument(doc);
                    // An editor opened earlier can still show the old text for a moment.
                    await eventually('the editor to show the typo', () => doc.getText().includes('"htpp"') || undefined);
                    const typo = await eventually('the unknown setting, with a suggestion', () =>
                        vscode.languages.getDiagnostics(doc.uri).find((d) => d.source === 'Hurl config' && /did you mean "http"/.test(d.message)));
                    const change = await eventuallyAsync('the "Change to" quick fix', async () =>
                        (await exec<vscode.CodeAction[]>('vscode.executeCodeActionProvider', doc.uri, typo.range)).find((a) => a.title === 'Change to "http"' && a.edit));
                    await vscode.workspace.applyEdit(change.edit!);
                    assert.match(doc.getText(), /"http": \{ "insecure": true \}/);
                    await doc.save();
                    await eventually('the problem to clear', () =>
                        vscode.languages.getDiagnostics(doc.uri).some((d) => d.source === 'Hurl config' && /htpp/.test(d.message)) ? undefined : true);
                } finally {
                    fs.writeFileSync(f('.hurl/settings.json'), settings);
                    if (env === undefined) {
                        fs.rmSync(f('.hurl/.env'), { force: true });
                    } else {
                        fs.writeFileSync(f('.hurl/.env'), env);
                    }
                    await vscode.commands.executeCommand('workbench.action.files.revert');
                    await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
                }
            }
        }],
        ['hurl.add', {
            how: 'palette Add... then Add Profile',
            run: async () => {
                const before = read('.hurl/settings.json');
                prompts.answer('Add Profile...', 'addpick');
                await exec('hurl.add');
                try {
                    assert.ok(JSON.parse(read('.hurl/settings.json')).profiles?.addpick, 'the Add quick pick ran Add Profile');
                } finally {
                    // Put the file back on disk and in any open editor of it.
                    await exec('workbench.action.files.saveAll');
                    fs.writeFileSync(f('.hurl/settings.json'), before);
                    const open = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === f('.hurl/settings.json'));
                    if (open) {
                        await vscode.window.showTextDocument(open);
                        await exec('workbench.action.files.revert');
                        await exec('workbench.action.closeActiveEditor');
                    }
                }
            }
        }],
        ['hurl.addCi', {
            how: 'palette: GitHub Actions',
            run: async () => {
                prompts.answer('GitHub Actions');
                await exec('hurl.addCi');
                const workflow = read(`.github/workflows/api-tests-${path.basename(ws())}.yml`);
                assert.match(workflow, /hurl-tools/);
                assert.ok(JSON.parse(read('.hurl/settings.json')).files.patterns.length > 0);
            }
        }],
        // Last: it adds a second project to the workspace.
        ['hurl.initProject', {
            how: 'Explorer context menu on an empty folder',
            run: async () => {
                fs.mkdirSync(f('newproj'));
                prompts.answer('This folder', 'http://127.0.0.1:1');
                await exec('hurl.initProject', uri('newproj'));
                assert.ok(fs.existsSync(f('newproj/.hurl/settings.json')));
                assert.match(read('newproj/.hurl/.env'), /127\.0\.0\.1:1/);

                // Files that are already there: no URL to give, and their variables are found.
                fs.mkdirSync(f('existing'));
                fs.writeFileSync(f('existing/a.hurl'), 'GET {{url}}/{{tenant}}\nHTTP 200\n');
                fs.writeFileSync(f('existing/vars.env'), 'url=http://127.0.0.1:2\n');
                prompts.answer('This folder');
                await exec('hurl.initProject', uri('existing'));
                assert.deepEqual(JSON.parse(read('existing/.hurl/settings.json')).variables.files, ['vars.env']);
                assert.match(read('existing/.hurl/.env'), /^# tenant=$/m);
                assert.ok(!fs.existsSync(f('existing/example.hurl')));
            }
        }]
    ];

    before(async () => {
        server = http.createServer((req, res) => {
            if (req.url === '/json') {
                res.setHeader('content-type', 'application/json');
                res.end(JSON.stringify({ id: 42, name: 'Ada' }));
            } else {
                res.end('hi');
            }
        });
        await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
        fs.writeFileSync(f('.hurl/.env'), `host=http://127.0.0.1:${(server.address() as { port: number }).port}\n`);
        api = (await vscode.extensions.getExtension('schroeder247.hurl')!.activate()) as HurlExtensionApi;
        // API sync applies without the Refactor Preview, which waits for a click.
        await vscode.workspace.getConfiguration('hurl.sync').update('previewChanges', false, vscode.ConfigurationTarget.Global);
        prompts.install();
    });

    after(() => {
        prompts.uninstall();
        server.close();
    });

    it('has a case for every command, and every hurl.* command it registers is in package.json', async () => {
        const contributed = pkg.contributes.commands.map((c) => c.command).sort();
        assert.deepStrictEqual(cases.map(([id]) => id).sort(), contributed);
        // VS Code adds focus, open and visibility commands for each view; those are not ours.
        const views = Object.values(pkg.contributes.views).flat().map((v) => v.id);
        const generated = (id: string) => views.some((v) => id.startsWith(`${v}.`) && /\.(focus|open|resetViewLocation|toggleVisibility|removeView)$/.test(id));
        const registered = (await vscode.commands.getCommands(true))
            .filter((id) => id.startsWith('hurl.') && !generated(id));
        assert.deepStrictEqual(registered.filter((id) => !contributed.includes(id)), [], 'registered but not in package.json');
        assert.deepStrictEqual(contributed.filter((id) => !registered.includes(id)), [], 'in package.json but not registered');
    });

    /** What the window looks like when a command does not come back, for the log of a run on CI. */
    const stallReport = (id: string) => {
        const now = Date.now();
        const changed = fs.readdirSync(ws(), { recursive: true, withFileTypes: true })
            .filter((e) => e.isFile())
            .map((e) => ({ file: path.join(e.parentPath, e.name), age: now - fs.statSync(path.join(e.parentPath, e.name)).mtimeMs }))
            .filter((e) => e.age < 60000)
            .sort((a, b) => b.age - a.age);
        return [
            `STALLED: ${id} has not finished after 45 s`,
            `  prompts so far: ${JSON.stringify(prompts.shown)}`,
            `  unsaved: ${JSON.stringify(vscode.workspace.textDocuments.filter((d) => d.isDirty).map((d) => d.uri.toString()))}`,
            `  tabs: ${JSON.stringify(tabs().map((t) => `${t.label}${t.isActive ? ' (active)' : ''}${t.isDirty ? ' (unsaved)' : ''}`))}`,
            `  written in the last minute: ${JSON.stringify(changed.map((e) => `${path.relative(ws(), e.file)} ${Math.round(e.age / 1000)} s ago`))}`,
            `  window focused: ${vscode.window.state.focused}`
        ].join('\n');
    };

    for (const [id, c] of cases) {
        it(`${id} (${c.how})`, async () => {
            let result: { shown: Shown[]; unused: number };
            const stalled = setTimeout(() => console.log(stallReport(id)), 45000);
            try {
                await c.run();
            } finally {
                clearTimeout(stalled);
                result = prompts.drain();
            }
            const { shown, unused } = result;
            assert.strictEqual(unused, 0, `${id} never asked ${unused} expected question(s); it showed ${JSON.stringify(shown)}`);
            const bad = shown.filter((s) => (s.kind === 'error' || (s.kind === 'warning' && !s.modal)) && !c.allowMessages?.test(s.text));
            assert.deepStrictEqual(bad, [], `${id} showed unexpected messages`);
        });
    }

    // Quick fixes, which are code actions rather than commands.
    const actionsFor = async (rel: string, text: string, want: RegExp) => {
        fs.writeFileSync(f(rel), text);
        const doc = await vscode.workspace.openTextDocument(uri(rel));
        await vscode.window.showTextDocument(doc);
        let diags: vscode.Diagnostic[];
        try {
            diags = await eventually(`diagnostics in ${rel}`, () => {
                const d = vscode.languages.getDiagnostics(doc.uri).filter((x) => want.test(x.message));
                return d.length ? d : undefined;
            });
        } catch (e) {
            // Say whether the language server still answers, and what Problems holds.
            const symbols = await Promise.race([
                vscode.commands.executeCommand<unknown[]>('vscode.executeDocumentSymbolProvider', doc.uri).then((s) => `symbols: ${JSON.stringify(s?.length)}`),
                new Promise<string>((r) => setTimeout(() => r('symbols: no answer in 5s'), 5000))
            ]);
            const all = vscode.languages.getDiagnostics().map(([u, ds]) => `${vscode.workspace.asRelativePath(u)}: ${ds.map((d) => `${d.source}:${d.message.slice(0, 60)}`).join(' | ')}`);
            throw new Error(`${(e as Error).message}\n${symbols}\n${all.join('\n')}`, { cause: e });
        }
        const actions = await vscode.commands.executeCommand<vscode.CodeAction[]>('vscode.executeCodeActionProvider', doc.uri, diags[0].range);
        return actions.map((a) => a.title);
    };

    it('offers quick fixes for a misspelled variable', async () => {
        const titles = await actionsFor('typo-var.hurl', 'GET {{hots}}/hello\nHTTP 200\n', /hots/);
        assert.ok(titles.includes('Change to {{host}}'), JSON.stringify(titles));
        assert.ok(titles.includes('Add hots to .hurl/.env'), JSON.stringify(titles));
    });

    it('offers a quick fix for a misspelled predicate', async () => {
        const titles = await actionsFor('typo-pred.hurl', 'GET {{host}}/json\nHTTP 200\n[Asserts]\njsonpath "$.id" exist\n', /Invalid predicate/);
        assert.ok(titles.includes('Change to exists'), JSON.stringify(titles));
    });

    it('offers "Add Hurl types" on a hand-written hook', async () => {
        const titles = await actionsFor('.hurl/scripts/plain.js', 'export function before({ vars }) {\n    vars.set("a", "b");\n}\n', /Add Hurl types/);
        assert.ok(titles.includes('Add Hurl types'), JSON.stringify(titles));
    });
});
