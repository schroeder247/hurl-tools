import * as path from 'path';
import * as vscode from 'vscode';
import { HurlCodeLensProvider, ResultDecorations } from './codelens';
import { buildPipeline, entryAtLine, hurlLiteral, parseEntries, pipelineToMermaid, sectionInsertion } from './model';
import { NOTEBOOK_TYPE, registerNotebook } from './notebook';
import { PipelinePanel } from './pipeline';
import { ProfilePicker } from './profiles';
import { ResponsePanel } from './response';
import { projectRoot, ResultStore, RunOptions, runHurl, setRunEnvironment } from './run';
import { ProjectSecrets } from './secrets';
import { ScriptTypes } from './scripts';
import { newProject } from './newProject';
import { ToolCommand } from './server';
import { HurlTestController } from './testing';
import { RequestLog } from './log';
import { summarize } from './logFormat';
import { readProfiles } from './profiles';
import { RunDiagnostics } from './problems';
import { nodeFile, RequestsView, requestArgs } from './views';

/** Context passed by `webview/context` menu items on a JSON value in the response viewer. */
interface JsonValueContext {
    jsonPath?: string;
    /** The value, JSON-encoded. */
    value?: string;
}

/**
 * Registers the editor workflows: Test Explorer, CodeLens, response viewer, pipeline view,
 * notebooks, profiles and their commands.
 */
export interface Workflows {
    store: ResultStore;
    secrets: ProjectSecrets;
    /** Active profile for the project that owns `file`. */
    profileFor(file: string): string | undefined;
}

export function registerWorkflows(context: vscode.ExtensionContext, tool: () => ToolCommand, output: vscode.OutputChannel): Workflows {
    const store = new ResultStore();
    const secrets = new ProjectSecrets(context.secrets);
    setRunEnvironment((root) => secrets.env(root));
    const profiles = new ProfilePicker(context.workspaceState);
    const profile = (file: string) => profiles.forFile(file);
    const tests = new HurlTestController(tool, store, profile);
    const lenses = new HurlCodeLensProvider(store);
    const scriptTypes = new ScriptTypes(context.extensionPath);
    const log = new RequestLog();
    trackHurlPresence(context);
    const requestsView = new RequestsView(store);

    /** Opens the log after a run, as `hurl.log.showOnRun` asks. */
    const revealLog = (failed: boolean) => {
        const when = vscode.workspace.getConfiguration('hurl.log').get<string>('showOnRun', 'onFailure');
        if (when === 'always' || (when === 'onFailure' && failed)) {
            log.show();
        }
    };

    context.subscriptions.push(
        store,
        secrets,
        profiles,
        tests,
        new ResultDecorations(store),
        vscode.languages.registerCodeLensProvider({ language: 'hurl', scheme: 'file' }, lenses),
        ...registerNotebook(tool, store, profile),
        scriptTypes,
        store.onDidChange((file) => scriptTypes.refreshFor(file)),
        store.onDidChange((file) => ResponsePanel.refresh(file, (line) => store.get(file, line))),
        log,
        store.onDidRecord((r) => log.append(r)),
        new RunDiagnostics(store),
        requestsView,
        vscode.window.createTreeView('hurl.requests', { treeDataProvider: requestsView, showCollapseAll: true })
    );

    /** Resolves a command's target: explicit (from CodeLens) or the active editor's cursor. */
    const target = (uri?: vscode.Uri, line1?: number): { file: string; line1: number } | undefined => {
        const fromView = requestArgs(uri);
        if (fromView) {
            [uri, line1] = fromView;
        }
        if (uri instanceof vscode.Uri && typeof line1 === 'number') {
            return { file: uri.fsPath, line1 };
        }
        const ed = vscode.window.activeTextEditor;
        if (!ed || ed.document.languageId !== 'hurl') {
            void vscode.window.showWarningMessage('Open a .hurl file and place the cursor in a request.');
            return undefined;
        }
        const entry = entryAtLine(parseEntries(ed.document.getText()), ed.selection.active.line);
        if (!entry) {
            void vscode.window.showWarningMessage('The cursor is not inside a Hurl request.');
            return undefined;
        }
        return { file: ed.document.uri.fsPath, line1: entry.line + 1 };
    };

    const execute = async (file: string, line1: number, opts: RunOptions, title: string) => {
        const doc = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === file);
        await doc?.save();
        return vscode.window.withProgress(
            { location: vscode.ProgressLocation.Window, title, cancellable: true },
            async (_p, token) => {
                const result = await runHurl(tool(), file, { ...opts, profile: profile(file) }, token);
                store.record(result);
                const entry = result.files[0]?.entries.find((e) => e.line === line1);
                revealLog(!entry || summarize(result).failed > 0);
                if (entry) {
                    ResponsePanel.show({ file, line: line1, result: entry });
                } else {
                    void failedToRun(`Hurl could not run line ${line1}`, result.stderr);
                }
                return entry;
            }
        );
    };

    /** Explains a run that produced no result, with a way to the log. */
    const failedToRun = async (what: string, stderr: string) => {
        const reason = stderr.split('\n').find((l) => l.startsWith('error:'))?.slice(7).trim();
        const choice = await vscode.window.showErrorMessage(`${what}${reason ? `: ${reason}` : '.'}`, 'Show Log');
        if (choice) {
            log.show();
        }
    };

    /** Runs every request in `file` and reports the outcome. */
    const runFile = async (file: string, explicitProfile?: string) => {
        const doc = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === file);
        await doc?.save();
        const name = path.basename(file);
        const result = await vscode.window.withProgress(
            { location: vscode.ProgressLocation.Notification, title: `Running ${name}`, cancellable: true },
            (_p, token) => runHurl(tool(), file, { profile: explicitProfile ?? profile(file) }, token)
        );
        store.record(result);
        const entries = result.files[0]?.entries ?? [];
        const { requests, failed, time } = summarize(result);
        revealLog(requests === 0 || failed > 0);
        if (requests === 0) {
            void failedToRun(`${name} did not run`, result.stderr);
            return;
        }
        // Show the first failure, or else the last response.
        const shown = entries.find((e) => e.calls.length === 0 || e.asserts.some((a) => !a.success)) ?? entries[entries.length - 1];
        if (vscode.workspace.getConfiguration('hurl.response').get<boolean>('showAfterRun', true)) {
            ResponsePanel.show({ file, line: shown.line, result: shown });
        }
        const message = `${name}: ${requests} request${requests === 1 ? '' : 's'}, ${failed ? `${failed} failed` : 'all passed'} (${time} ms)`;
        if (!failed) {
            vscode.window.setStatusBarMessage(`$(pass) ${message}`, 5000);
            return;
        }
        // Not awaited: the command finishes with the run, not when the message closes.
        void vscode.window.showErrorMessage(message, 'Show Problems', 'Show Log').then((pick) => {
            if (pick === 'Show Problems') {
                void vscode.commands.executeCommand('workbench.actions.view.problems');
            } else if (pick === 'Show Log') {
                log.show();
            }
        });
    };

    /** The .hurl file a command targets: a view item, an explorer file, or the active editor. */
    const fileTarget = (arg?: unknown): string | undefined => {
        const uri = nodeFile(arg) ?? (arg instanceof vscode.Uri ? arg : vscode.window.activeTextEditor?.document.uri);
        if (!uri || !uri.fsPath.endsWith('.hurl')) {
            void vscode.window.showWarningMessage('Open a .hurl file first.');
            return undefined;
        }
        return uri.fsPath;
    };

    const insertIntoEntry = async (section: 'Asserts' | 'Captures', line: (status?: number) => string) => {
        const panel = ResponsePanel.current();
        if (!panel) {
            return;
        }
        const { file, line: line1, result } = panel.source;
        const doc = await vscode.workspace.openTextDocument(file);
        const entry = entryAtLine(parseEntries(doc.getText()), line1 - 1);
        if (!entry || entry.line !== line1 - 1) {
            void vscode.window.showWarningMessage('The request moved since it ran. Send it again first.');
            return;
        }
        const status = result.calls.at(-1)?.response.status;
        const ins = sectionInsertion(doc.getText(), entry, section, line(status), status);
        const edit = new vscode.WorkspaceEdit();
        const pos = ins.atLine >= doc.lineCount ? doc.lineAt(doc.lineCount - 1).range.end : new vscode.Position(ins.atLine, 0);
        const text = ins.atLine >= doc.lineCount ? `\n${ins.text.replace(/\n$/, '')}` : ins.text;
        edit.insert(doc.uri, pos, text);
        await vscode.workspace.applyEdit(edit);
        const ed = await vscode.window.showTextDocument(doc, { viewColumn: vscode.ViewColumn.One, preserveFocus: true });
        const added = new vscode.Position(Math.min(ins.atLine + ins.text.split('\n').length - 2, doc.lineCount - 1), 0);
        ed.revealRange(new vscode.Range(added, added), vscode.TextEditorRevealType.InCenterIfOutsideViewport);
    };

    const valueOf = (c?: JsonValueContext): unknown => {
        try {
            return c?.value !== undefined ? JSON.parse(c.value) : undefined;
        } catch {
            return c?.value;
        }
    };

    const reg = (id: string, fn: (...args: any[]) => unknown) => context.subscriptions.push(vscode.commands.registerCommand(id, fn));

    reg('hurl.sendRequest', async (uri?: vscode.Uri, line1?: number) => {
        const t = target(uri, line1);
        if (t) {
            await execute(t.file, t.line1, { atLine: t.line1 }, `Hurl: sending ${path.basename(t.file)}:${t.line1}`);
        }
    });

    reg('hurl.runFile', async (arg?: unknown) => {
        const file = fileTarget(arg);
        if (file) {
            await runFile(file);
        }
    });

    reg('hurl.runFileWithProfile', async (arg?: unknown) => {
        const file = fileTarget(arg);
        if (!file) {
            return;
        }
        const names = readProfiles(projectRoot(file));
        if (!names.length) {
            void vscode.window.showInformationMessage('This project has no profiles. Add them under "profiles" in .hurl/settings.json.');
            return;
        }
        const picked = await vscode.window.showQuickPick(names, { title: `Run ${path.basename(file)} with profile` });
        if (picked) {
            await runFile(file, picked);
        }
    });

    reg('hurl.showLog', () => log.show());
    reg('hurl.refreshRequests', () => requestsView.refresh(true));

    reg('hurl.runToHere', async (uri?: vscode.Uri, line1?: number) => {
        const t = target(uri, line1);
        if (t) {
            await execute(t.file, t.line1, { toLine: t.line1 }, `Hurl: running ${path.basename(t.file)} to line ${t.line1}`);
        }
    });

    reg('hurl.debugToHere', async (uri?: vscode.Uri, line1?: number) => {
        const file = nodeFile(uri);
        if (file && !requestArgs(uri)) {
            [uri, line1] = [file, 1];
        }
        const t = target(uri, line1);
        if (t) {
            await vscode.debug.startDebugging(vscode.workspace.getWorkspaceFolder(vscode.Uri.file(t.file)), {
                type: 'hurl', request: 'launch', name: `Debug ${path.basename(t.file)}`, program: t.file, profile: profile(t.file)
            });
        }
    });

    reg('hurl.copyAsCurl', async (uri?: vscode.Uri, line1?: number) => {
        const t = target(uri, line1);
        if (!t) {
            return;
        }
        const entry = store.get(t.file, t.line1) ?? await execute(t.file, t.line1, { atLine: t.line1 }, 'Hurl: resolving request');
        if (entry?.curl_cmd) {
            await vscode.env.clipboard.writeText(entry.curl_cmd);
            vscode.window.setStatusBarMessage('Copied cURL command', 2000);
        }
    });

    reg('hurl.showResponse', async (uri?: vscode.Uri, line1?: number) => {
        const t = target(uri, line1);
        const entry = t && store.get(t.file, t.line1);
        if (t && entry) {
            ResponsePanel.show({ file: t.file, line: t.line1, result: entry }, false);
        } else if (t) {
            await vscode.commands.executeCommand('hurl.sendRequest', vscode.Uri.file(t.file), t.line1);
        }
    });

    reg('hurl.showPipeline', (uri?: vscode.Uri) => {
        uri = nodeFile(uri) ?? uri;
        const doc = uri instanceof vscode.Uri
            ? vscode.workspace.textDocuments.find((d) => d.uri.toString() === uri.toString())
            : vscode.window.activeTextEditor?.document;
        if (doc?.languageId === 'hurl') {
            PipelinePanel.show(doc, store);
        } else if (uri instanceof vscode.Uri) {
            void vscode.workspace.openTextDocument(uri).then((d) => PipelinePanel.show(d, store));
        } else {
            void vscode.window.showWarningMessage('Open a .hurl file to see its pipeline.');
        }
    });

    reg('hurl.copyPipelineMermaid', async (uri?: vscode.Uri) => {
        const doc = uri ? await vscode.workspace.openTextDocument(uri) : vscode.window.activeTextEditor?.document;
        if (!doc) {
            return;
        }
        await vscode.env.clipboard.writeText('```mermaid\n' + pipelineToMermaid(buildPipeline(parseEntries(doc.getText()))) + '```\n');
        vscode.window.setStatusBarMessage('Copied pipeline as Mermaid', 2000);
    });

    reg('hurl.openAsNotebook', async (uri?: vscode.Uri) => {
        uri = nodeFile(uri) ?? uri;
        const target = uri ?? vscode.window.activeTextEditor?.document.uri;
        if (target) {
            await vscode.commands.executeCommand('vscode.openWith', target, NOTEBOOK_TYPE);
        }
    });

    reg('hurl.runFolder', async (uri?: vscode.Uri) => {
        const folder = uri ?? vscode.workspace.workspaceFolders?.[0]?.uri;
        if (!folder) {
            return;
        }
        const items: vscode.TestItem[] = [];
        tests.controller.items.forEach((i) => {
            if (i.uri && (i.uri.fsPath === folder.fsPath || i.uri.fsPath.startsWith(folder.fsPath + path.sep))) {
                items.push(i);
            }
        });
        if (items.length === 0) {
            void vscode.window.showInformationMessage('No .hurl files found in this folder.');
            return;
        }
        const cts = new vscode.CancellationTokenSource();
        await tests.run(new vscode.TestRunRequest(items), cts.token);
        void vscode.commands.executeCommand('workbench.view.testing.focus');
    });

    reg('hurl.newRequest', async (uri?: vscode.Uri) => {
        const dir = uri?.fsPath ?? vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
        if (!dir) {
            return;
        }
        const name = await vscode.window.showInputBox({ title: 'New Hurl request', prompt: 'File name', value: 'request.hurl', validateInput: (v) => (v.trim() ? undefined : 'Enter a name') });
        if (!name) {
            return;
        }
        const file = vscode.Uri.file(path.join(dir, name.endsWith('.hurl') ? name : `${name}.hurl`));
        await vscode.workspace.fs.writeFile(file, Buffer.from('GET https://example.org\nHTTP 200\n'));
        await vscode.window.showTextDocument(file);
    });

    reg('hurl.initProject', async (uri?: vscode.Uri) => {
        await newProject(tool, output, uri);
    });

    reg('hurl.gettingStarted', () =>
        vscode.commands.executeCommand('workbench.action.openWalkthrough', `${context.extension.id}#gettingStarted`, false));

    reg('hurl.response.addAssert', (c?: JsonValueContext) =>
        insertIntoEntry('Asserts', () => `jsonpath "${c?.jsonPath ?? '$'}" == ${hurlLiteral(valueOf(c))}`));

    reg('hurl.response.captureValue', async (c?: JsonValueContext) => {
        const suggested = (c?.jsonPath ?? 'value').split(/[.[\]'"]+/).filter(Boolean).pop()?.replace(/[^A-Za-z0-9_]/g, '_') ?? 'value';
        const name = await vscode.window.showInputBox({ title: 'Capture as variable', value: /^\d/.test(suggested) ? `value_${suggested}` : suggested, validateInput: (v) => (/^[A-Za-z_][A-Za-z0-9_-]*$/.test(v) ? undefined : 'Use letters, digits, - and _') });
        if (name) {
            await insertIntoEntry('Captures', () => `${name}: jsonpath "${c?.jsonPath ?? '$'}"`);
        }
    });

    reg('hurl.response.copyJsonPath', async (c?: JsonValueContext) => {
        if (c?.jsonPath) {
            await vscode.env.clipboard.writeText(c.jsonPath);
            vscode.window.setStatusBarMessage(`Copied ${c.jsonPath}`, 2000);
        }
    });

    reg('hurl.response.copyValue', async (c?: JsonValueContext) => {
        const v = valueOf(c);
        await vscode.env.clipboard.writeText(typeof v === 'string' ? v : JSON.stringify(v, null, 2));
    });

    reg('hurl.testing.copyAsCurl', async (item?: vscode.TestItem) => {
        if (item?.uri && item.range) {
            await vscode.commands.executeCommand('hurl.copyAsCurl', item.uri, item.range.start.line + 1);
        }
    });

    reg('hurl.testing.showResponse', async (item?: vscode.TestItem) => {
        if (item?.uri && item.range) {
            await vscode.commands.executeCommand('hurl.showResponse', item.uri, item.range.start.line + 1);
        }
    });

    return { store, secrets, profileFor: profile };
}

/**
 * Sets the `hurl.workspaceHasHurl` context key, which shows the Hurl view and project
 * commands only where there is something for them to work on.
 */
function trackHurlPresence(context: vscode.ExtensionContext): void {
    const update = async () => {
        const found = await vscode.workspace.findFiles('{**/*.hurl,**/.hurl/settings.json}', '**/node_modules/**', 1);
        await vscode.commands.executeCommand('setContext', 'hurl.workspaceHasHurl', found.length > 0);
    };
    const watcher = vscode.workspace.createFileSystemWatcher('**/{*.hurl,.hurl/settings.json}', false, true, false);
    context.subscriptions.push(watcher, watcher.onDidCreate(update), watcher.onDidDelete(update), vscode.workspace.onDidChangeWorkspaceFolders(update));
    void update();
}
