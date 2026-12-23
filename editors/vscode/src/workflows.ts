import { registerAnatomy } from './anatomyView';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { CookiesView } from './cookies';
import { registerSnippets } from './snippets';
import { ConfigCheck } from './configCheck';
import { registerQuickFixes } from './quickFixes';
import { HurlCodeLensProvider, ResultDecorations } from './codelens';
import { dataFlowToMermaid } from './dataFlow';
import { entryAtLine, parseEntries, sectionInsertion } from './model';
import { NOTEBOOK_TYPE, registerNotebook } from './notebook';
import { dataFlowOf, openAt, PipelinePanel } from './pipeline';
import { AuthManager } from './auth';
import { ProfilePicker } from './profiles';
import { ResponsePanel } from './response';
import { responseDocs } from './responseDocs';
import { contextValue, responseAssert, responseQuery, ResponseValueContext, suggestedCaptureName } from './responseQuery';
import { entryFailed, projectRoot, ResultStore, RunOptions, runHurl, setAuthPrompt, setRunEnvironment, setSecretSaver } from './run';
import { ProjectSecrets } from './secrets';
import { ScriptTypes } from './scripts';
import { newProject } from './newProject';
import { newRequestTemplate } from './project';
import { ToolCommand } from './server';
import { HurlTestController } from './testing';
import { RequestLog } from './log';
import { summarize } from './logFormat';
import { readProfiles } from './profiles';
import { addCi } from './ci';
import { findHurlFiles, onFoldersChange } from './discovery';
import { RunDiagnostics } from './problems';
import { Scratch } from './scratch';
import { ApiSync } from './sync';
import { RESTRICTED_MESSAGE } from './trust';
import { readText, ResponsesView, ScriptsView, targetProject, VariablesView } from './sidebar';
import { nodeFile, RequestsView, requestArgs } from './views';

/**
 * Registers the editor workflows: Test Explorer, CodeLens, response viewer, pipeline view,
 * notebooks, profiles and their commands.
 */
export interface Workflows {
    store: ResultStore;
    secrets: ProjectSecrets;
    /** Active profile for the project that owns `file`. */
    profileFor(file: string): string | undefined;
    /** The active profile of each project, and when one changes. */
    profiles: ProfilePicker;
    tests: HurlTestController;
}

export function registerWorkflows(context: vscode.ExtensionContext, tool: () => ToolCommand, output: vscode.OutputChannel): Workflows {
    const store = new ResultStore();
    const secrets = new ProjectSecrets(context.secrets);
    setRunEnvironment((root) => secrets.env(root));
    setSecretSaver(async (root, name, value) => {
        await secrets.store(root, name, value);
        output.appendLine(`Saved secret ${name} from a script hook to the keychain.`);
    });
    const profiles = new ProfilePicker(context.workspaceState);
    const profile = (file: string) => profiles.forFile(file);
    const auth = new AuthManager(tool, secrets, profiles, output);
    // A run that stopped because nobody signed in offers to sign in.
    setAuthPrompt((root, message) => {
        void vscode.window.showWarningMessage(message, 'Sign In').then((b) => {
            if (b) {
                void auth.signIn(root);
            }
        });
    });
    const tests = new HurlTestController(tool, store, profile, profiles.onDidChange);
    const lenses = new HurlCodeLensProvider(store);
    const scriptTypes = new ScriptTypes(context.extensionPath);
    const log = new RequestLog();
    trackHurlPresence(context);
    // Find the tests now, so Run Folder and the Testing view have them from the start.
    setTimeout(() => void tests.ensureDiscovered(), 1000);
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
        store.watchCache(),
        secrets,
        profiles,
        auth,
        tests,
        new ResultDecorations(store),
        vscode.languages.registerCodeLensProvider({ language: 'hurl', scheme: 'file' }, lenses),
        ...registerAnatomy(),
        registerSnippets(),
        registerQuickFixes(),
        ...registerNotebook(tool, store, profile),
        scriptTypes,
        store.onDidChange((file) => scriptTypes.refreshFor(file)),
        store.watchEdits(),
        store.onDidMove(({ file, lines }) => {
            ResponsePanel.moved(file, lines);
            responseDocs.moved(file, lines);
        }),
        store.onDidChange((file) => ResponsePanel.refresh(file, (line) => store.get(file, line))),
        log,
        store.onDidRecord((r) => log.append(r)),
        new RunDiagnostics(store),
        new ApiSync(tool, log.channel),
        new ConfigCheck(tool),
        requestsView,
        vscode.window.createTreeView('hurl.requests', { treeDataProvider: requestsView, showCollapseAll: true })
    );

    // The rest of the Hurl sidebar: variables, scripts and responses, edited in place.
    const variablesView = new VariablesView(secrets, profiles, store, auth);
    const scriptsView = new ScriptsView();
    const responsesView = new ResponsesView(store);
    const cookiesView = new CookiesView(tool, profiles);
    context.subscriptions.push(
        variablesView, scriptsView, responsesView, cookiesView,
        vscode.window.createTreeView('hurl.variables', { treeDataProvider: variablesView, showCollapseAll: true }),
        vscode.window.createTreeView('hurl.scripts', { treeDataProvider: scriptsView }),
        vscode.window.createTreeView('hurl.responses', { treeDataProvider: responsesView }),
        cookiesView.view = vscode.window.createTreeView('hurl.cookies', { treeDataProvider: cookiesView, showCollapseAll: true })
    );
    context.subscriptions.push(store.onDidRecord(() => cookiesView.soon()));
    const viewCommands: Record<string, (node: any) => unknown> = {
        'hurl.var.add': (n) => variablesView.add(n),
        'hurl.var.edit': (n) => variablesView.edit(n),
        'hurl.var.rename': (n) => variablesView.rename(n),
        'hurl.var.delete': (n) => variablesView.remove(n),
        'hurl.var.copyReference': (n) => variablesView.copyReference(n),
        'hurl.var.openFile': (n) => variablesView.openFile(n),
        'hurl.var.clearCache': (n) => variablesView.clearCache(n),
        'hurl.vars.refresh': () => variablesView.refresh(),
        'hurl.vars.showLevels': (n) => variablesView.showLevels(n),
        'hurl.profile.add': (n) => variablesView.addProfile(n),
        'hurl.profile.rename': (n) => variablesView.renameProfile(n),
        'hurl.profile.delete': (n) => variablesView.removeProfile(n),
        'hurl.profile.use': (n) => variablesView.useProfile(n),
        'hurl.script.new': (n) => scriptsView.create(n),
        'hurl.script.attach': (n) => scriptsView.attach(n),
        'hurl.script.delete': (n) => scriptsView.remove(n),
        'hurl.responses.openResponse': (n) => responsesView.open(n),
        'hurl.responses.compare': (n) => responsesView.compare(n),
        'hurl.responses.clearSession': () => responsesView.clearSession(),
        'hurl.responses.clearCache': () => responsesView.clearCache(),
        'hurl.responses.clearHistory': () => responsesView.clearHistory(),
        'hurl.responses.openInEditor': (n) => responsesView.openInEditor(n),
        'hurl.responses.compareWith': (n) => responsesView.compareWith(n),
        'hurl.responses.compareRuns': (n) => responsesView.compareRuns(n),
        'hurl.responses.rerun': (n) => responsesView.rerun(n),
        'hurl.responses.openFile': (n) => responsesView.openFile(n),
        'hurl.responses.pin': (n) => responsesView.pin(n, true),
        'hurl.responses.openLog': (n) => responsesView.openLog(n),
        'hurl.responses.openTrace': (n) => responsesView.openTrace(n),
        'hurl.responses.unpin': (n) => responsesView.pin(n, false),
        'hurl.responses.delete': (n) => responsesView.delete(n),
        'hurl.cookies.show': () => cookiesView.show(),
        'hurl.cookies.refresh': () => cookiesView.refresh(),
        'hurl.cookies.add': (n) => cookiesView.add(n),
        'hurl.cookies.edit': (n) => cookiesView.edit(n),
        'hurl.cookies.copyValue': (n) => cookiesView.copy(n),
        'hurl.cookies.openSource': (n) => cookiesView.openSource(n),
        'hurl.cookies.delete': (n) => cookiesView.remove(n),
        'hurl.cookies.clear': (n) => cookiesView.clear(n)
    };
    for (const [id, fn] of Object.entries(viewCommands)) {
        context.subscriptions.push(vscode.commands.registerCommand(id, fn));
    }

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
        const text = ed.document.getText();
        const entries = parseEntries(text);
        // Above the first request (a title comment, blank lines): that one.
        const entry = entryAtLine(entries, ed.selection.active.line, text) ?? entries[0];
        if (!entry) {
            void vscode.window.showWarningMessage('This file has no request to send yet.');
            return undefined;
        }
        return { file: ed.document.uri.fsPath, line1: entry.line + 1 };
    };

    /** The text of `file`: the open editor's, else the file on disk. */
    const textOf = (file: string) =>
        vscode.workspace.textDocuments.find((d) => d.uri.fsPath === file)?.getText() ?? readText(file);
    /** The last request run from the editor, by its number in the file so edits don't move it. */
    let last: { file: string; index: number; opts: RunOptions; title: string } | undefined;
    const execute = async (file: string, line1: number, opts: RunOptions, title: string) => {
        const index = entryAtLine(parseEntries(textOf(file)), line1 - 1)?.index;
        if (index !== undefined) {
            last = { file, index, opts, title };
        }
        const doc = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === file);
        await doc?.save();
        // Formatting on save can move the request.
        const saved = parseEntries(textOf(file)).find((e) => e.index === index);
        if (saved && saved.line + 1 !== line1) {
            opts = { ...opts, ...(opts.atLine === line1 && { atLine: saved.line + 1 }), ...(opts.toLine === line1 && { toLine: saved.line + 1 }) };
            line1 = saved.line + 1;
        }
        outcome.hide();
        return vscode.window.withProgress(
            { location: vscode.ProgressLocation.Window, title, cancellable: true },
            async (_p, token) => {
                const result = await runHurl(tool(), file, { ...opts, profile: profile(file) }, token);
                if (result.cancelled) {
                    return undefined;
                }
                store.record(result);
                const entry = result.files[0]?.entries.find((e) => e.line === line1);
                if (!entry && result.exitCode === 0) {
                    showOutcome(true, `Line ${line1} is skipped by its [Options], so nothing was sent`);
                    return undefined;
                }
                revealLog(!entry || summarize(result).failed > 0);
                if (entry) {
                    ResponsePanel.show({ file, line: line1, result: entry });
                } else {
                    failedToRun(`Hurl could not run line ${line1}`, result.stderr, file);
                }
                return entry;
            }
        );
    };

    /**
     * The outcome of the last run in the status bar. A notification can't be taken back, so
     * a failure shown as one stayed beside the next run's success; this one is replaced by
     * the next run. A failure stays until then, a pass for a few seconds.
     */
    const outcome = vscode.window.createStatusBarItem('hurl.runOutcome', vscode.StatusBarAlignment.Left, 1000);
    outcome.name = 'Hurl: Last Run';
    let outcomeTimer: NodeJS.Timeout | undefined;
    context.subscriptions.push(
        outcome,
        { dispose: () => clearTimeout(outcomeTimer) },
        // A run in a terminal is newer than the editor's last outcome.
        store.onDidRecord((r) => r.outside && outcome.hide())
    );
    const showOutcome = (ok: boolean, text: string, command?: string | vscode.Command, tooltip?: string) => {
        clearTimeout(outcomeTimer);
        outcome.text = `$(${ok ? 'pass' : 'error'}) ${text}`;
        outcome.tooltip = tooltip ?? text;
        outcome.backgroundColor = ok ? undefined : new vscode.ThemeColor('statusBarItem.errorBackground');
        outcome.command = command;
        outcome.show();
        if (ok) {
            outcomeTimer = setTimeout(() => outcome.hide(), 5000);
        }
    };

    /** Explains a run that produced no result, with a way to the log. */
    const failedToRun = (what: string, stderr: string, file?: string) => {
        if (stderr === RESTRICTED_MESSAGE) {
            outcome.hide();
            return; // ensureTrusted already explained it, with a way to trust the folder.
        }
        // A secret this machine has not stored yet, typical of a fresh clone: offer to set it.
        const secret = /the secret "([^"]+)" is not set/.exec(stderr)?.[1];
        if (secret) {
            const text = `${what}: secret ${secret} is not set`;
            showOutcome(false, text, { command: 'hurl.setSecret', title: 'Set Secret', arguments: [file ? vscode.Uri.file(file) : undefined, secret] },
                `${what}: the secret ${secret} is not set on this machine.\nClick to set it.`);
            return;
        }
        const reason = stderr.split('\n').find((l) => /^error:/i.test(l))?.slice(6).trim();
        showOutcome(false, `${what}${reason ? `: ${reason}` : ''}`, 'hurl.showLog', `${what}${reason ? `: ${reason}` : '.'}\nClick to show the log.`);
    };

    /** Runs every request in `file` and reports the outcome. */
    const runFile = async (file: string, explicitProfile?: string) => {
        const doc = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === file);
        await doc?.save();
        const name = path.basename(file);
        outcome.hide();
        const result = await vscode.window.withProgress(
            { location: vscode.ProgressLocation.Notification, title: `Running ${name}`, cancellable: true },
            (_p, token) => runHurl(tool(), file, { profile: explicitProfile ?? profile(file) }, token)
        );
        if (result.cancelled) {
            return;
        }
        store.record(result);
        const entries = result.files[0]?.entries ?? [];
        const { requests, failed, time } = summarize(result);
        if (requests === 0 && result.exitCode === 0) {
            showOutcome(true, `${name}: ${parseEntries(textOf(file)).length ? 'every request is skipped by its [Options]' : 'no requests to run'}`);
            return;
        }
        revealLog(requests === 0 || failed > 0);
        if (requests === 0) {
            failedToRun(`${name} did not run`, result.stderr, file);
            return;
        }
        // Show the first failure, or else the last response that was sent.
        const shown = entries.find(entryFailed) ?? [...entries].reverse().find((e) => e.calls.length > 0) ?? entries[entries.length - 1];
        if (vscode.workspace.getConfiguration('hurl.response').get<boolean>('showAfterRun', true)) {
            ResponsePanel.show({ file, line: shown.line, result: shown });
        }
        const message = `${name}: ${requests} request${requests === 1 ? '' : 's'}, ${failed ? `${failed} failed` : 'all passed'} (${time} ms)`;
        if (!failed) {
            showOutcome(true, message);
            return;
        }
        showOutcome(false, message, 'workbench.actions.view.problems', `${message}\nClick to show the failures in Problems.`);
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

    const scratch = new Scratch(context.globalStorageUri);
    /** Commands that run the active editor's requests keep an unsaved tab as a scratch file first. */
    const fromEditor = async (uri?: unknown) => {
        if (uri === undefined || (uri instanceof vscode.Uri && uri.scheme === 'untitled')) {
            return scratch.adoptUntitled();
        }
        return false;
    };

    const reg = (id: string, fn: (...args: any[]) => unknown) => context.subscriptions.push(vscode.commands.registerCommand(id, fn));

    reg('hurl.newScratch', () => scratch.open());

    reg('hurl.sendRequest', async (uri?: vscode.Uri, line1?: number) => {
        if (await fromEditor(uri)) {
            uri = undefined;
        }
        const t = target(uri, line1);
        if (t) {
            await execute(t.file, t.line1, { atLine: t.line1 }, `Hurl: sending ${path.basename(t.file)}:${t.line1}`);
        }
    });

    reg('hurl.runFile', async (arg?: unknown) => {
        if (await fromEditor(arg)) {
            arg = undefined;
        }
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
    reg('hurl.addCi', () => addCi());
    reg('hurl.rerunLast', async () => {
        const entry = last && parseEntries(textOf(last.file)).find((e) => e.index === last!.index);
        if (last && entry) {
            const line1 = entry.line + 1;
            const opts = { ...last.opts, ...(last.opts.atLine !== undefined ? { atLine: line1 } : {}), ...(last.opts.toLine !== undefined ? { toLine: line1 } : {}) };
            await execute(last.file, line1, opts, last.title.replace(/:\d+$|line \d+$/, (m) => m.replace(/\d+/, String(line1))));
        } else if (last) {
            void vscode.window.showWarningMessage(`Request ${last.index} of ${path.basename(last.file)} is gone; send a request first.`);
        } else {
            void vscode.window.showInformationMessage('Send a request first; this runs it again.');
        }
    });
    reg('hurl.refreshRequests', () => requestsView.refresh(true));

    reg('hurl.runToHere', async (uri?: vscode.Uri, line1?: number) => {
        if (await fromEditor(uri)) {
            uri = undefined;
        }
        const t = target(uri, line1);
        if (t) {
            await execute(t.file, t.line1, { toLine: t.line1 }, `Hurl: running ${path.basename(t.file)} to line ${t.line1}`);
        }
    });

    // Runs the earlier requests and pauses before this one (a whole file from the Explorer
    // or Requests view runs to its breakpoints).
    reg('hurl.debugToHere', async (uri?: vscode.Uri, line1?: number) => {
        if (await fromEditor(uri)) {
            uri = undefined;
        }
        const file = nodeFile(uri);
        const wholeFile = !!file && !requestArgs(uri);
        if (wholeFile) {
            [uri, line1] = [file, 1];
        }
        const t = target(uri, line1);
        if (t) {
            await vscode.debug.startDebugging(vscode.workspace.getWorkspaceFolder(vscode.Uri.file(t.file)), {
                type: 'hurl', request: 'launch', name: `Debug ${path.basename(t.file)}`, program: t.file, profile: profile(t.file),
                ...(wholeFile ? {} : { stopAtLine: t.line1 })
            });
        }
    });

    reg('hurl.copyAsCurl', async (uri?: vscode.Uri, line1?: number) => {
        const t = target(uri, line1);
        if (!t) {
            return;
        }
        let entry = store.get(t.file, t.line1);
        if (!entry || store.edited(t.file, t.line1)) {
            // Hurl makes the cURL command as it sends the request: don't send one by
            // surprise (a DELETE, a POST that creates something).
            const send = 'Send and Copy';
            const pick = await vscode.window.showWarningMessage(
                `This request ${entry ? 'changed since it was sent' : "hasn't been sent yet"}. Its cURL command comes from sending it.`,
                { modal: true },
                send
            );
            if (pick !== send) {
                return;
            }
            entry = await execute(t.file, t.line1, { atLine: t.line1 }, 'Hurl: resolving request');
        }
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
            PipelinePanel.show(doc, store, (r) => profiles.forRoot(r), profiles.onDidChange);
        } else if (uri instanceof vscode.Uri) {
            void vscode.workspace.openTextDocument(uri).then((d) => PipelinePanel.show(d, store, (r) => profiles.forRoot(r), profiles.onDidChange));
        } else {
            void vscode.window.showWarningMessage('Open a .hurl file to see its pipeline.');
        }
    });

    reg('hurl.copyPipelineMermaid', async (uri?: vscode.Uri) => {
        const doc = uri ? await vscode.workspace.openTextDocument(uri) : vscode.window.activeTextEditor?.document;
        if (!doc) {
            return;
        }
        const flow = dataFlowOf(doc.getText(), doc.uri.fsPath, store, profiles.forFile(doc.uri.fsPath));
        await vscode.env.clipboard.writeText('```mermaid\n' + dataFlowToMermaid(flow, path.basename(doc.uri.fsPath)) + '```\n');
        vscode.window.setStatusBarMessage('Copied pipeline as Mermaid', 2000);
    });

    // Right-click on anything in the pipeline: the webview passes its path and line.
    type PipelineItem = { path?: string; line?: number; character?: number };
    reg('hurl.pipeline.openInEditor', async (item?: PipelineItem) => {
        const target = item?.path ?? vscode.window.activeTextEditor?.document.uri.fsPath;
        if (!target) {
            return;
        }
        if (fs.existsSync(target) && fs.statSync(target).isDirectory()) {
            await vscode.commands.executeCommand('revealInExplorer', vscode.Uri.file(target));
        } else {
            await openAt(target, item?.line, item?.character);
        }
    });
    reg('hurl.pipeline.revealInExplorer', async (item?: PipelineItem) => {
        const target = item?.path ?? vscode.window.activeTextEditor?.document.uri.fsPath;
        if (target) {
            await vscode.commands.executeCommand('revealInExplorer', vscode.Uri.file(target));
        }
    });

    reg('hurl.openAsNotebook', async (uri?: vscode.Uri) => {
        uri = nodeFile(uri) ?? uri;
        const target = uri ?? vscode.window.activeTextEditor?.document.uri;
        if (target) {
            await vscode.commands.executeCommand('vscode.openWith', target, NOTEBOOK_TYPE);
        }
    });

    const runTests = async (items: vscode.TestItem[], empty: string) => {
        if (items.length === 0) {
            void vscode.window.showInformationMessage(empty);
            return;
        }
        const cts = new vscode.CancellationTokenSource();
        void vscode.commands.executeCommand('workbench.view.testing.focus');
        // The files of a folder or the workspace, so it starts fresh as those do.
        await tests.run(new vscode.TestRunRequest(items), cts.token, true);
    };

    reg('hurl.runFolder', async (arg?: unknown) => {
        let folder = nodeFile(arg) ?? (arg instanceof vscode.Uri ? arg : undefined);
        if (!folder) {
            const picked = await vscode.window.showOpenDialog({
                canSelectFolders: true, canSelectFiles: false, canSelectMany: false,
                defaultUri: vscode.workspace.workspaceFolders?.[0]?.uri, openLabel: 'Run Hurl files'
            });
            folder = picked?.[0];
        }
        if (folder) {
            await runTests(await tests.filesUnder(folder.fsPath), `No Hurl requests in ${vscode.workspace.asRelativePath(folder, true)}.`);
        }
    });

    reg('hurl.runWorkspace', async () => runTests(await tests.allFiles(), 'No Hurl requests in this workspace.'));

    reg('hurl.newRequest', async (uri?: vscode.Uri) => {
        // Beside the open .hurl file, else in the project (asked when there are several).
        const active = vscode.window.activeTextEditor?.document;
        const dir = uri?.fsPath
            ?? (active?.languageId === 'hurl' && active.uri.scheme === 'file' ? path.dirname(active.uri.fsPath) : undefined)
            ?? (await targetProject('Add the request to which project?'))
            ?? vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
        if (!dir) {
            return;
        }
        const target = (v: string) => path.join(dir, v.trim().endsWith('.hurl') ? v.trim() : `${v.trim()}.hurl`);
        const name = await vscode.window.showInputBox({
            title: 'New Hurl request',
            prompt: `File name, in ${vscode.workspace.asRelativePath(dir, true)}`,
            value: 'request.hurl',
            valueSelection: [0, 'request'.length],
            validateInput: (v) => (!v.trim() ? 'Enter a name' : fs.existsSync(target(v)) ? `${path.basename(target(v))} already exists` : undefined)
        });
        if (!name) {
            return;
        }
        const file = vscode.Uri.file(target(name));
        await vscode.workspace.fs.writeFile(file, Buffer.from(newRequestTemplate(projectRoot(file.fsPath))));
        await vscode.window.showTextDocument(file);
    });

    reg('hurl.initProject', async (uri?: vscode.Uri) => {
        await newProject(tool, output, uri);
    });

    // One Add entry point: the sidebar's Add drop-down, and this quick pick for the palette.
    reg('hurl.add', async () => {
        const syncOn = vscode.workspace.getConfiguration('hurl').get<boolean>('sync.enabled', true);
        type Pick = vscode.QuickPickItem & { command?: string };
        const sep = (label: string): Pick => ({ label, kind: vscode.QuickPickItemKind.Separator });
        const items: Pick[] = [
            sep('Requests'),
            { label: '$(new-file) New Request File...', detail: 'A .hurl file with one request to start from', command: 'hurl.newRequest' },
            { label: '$(edit) New Scratch Request', detail: 'Try something without naming a file, kept out of Git', command: 'hurl.newScratch' },
            ...(syncOn ? [{ label: '$(cloud-download) Pull from OpenAPI/Swagger...', detail: 'Generate requests and schemas from an API description', command: 'hurl.sync.pull' }] : []),
            sep('Values'),
            { label: '$(symbol-variable) Add Variable...', detail: 'In settings.json, a .env file or the keychain', command: 'hurl.var.add' },
            { label: '$(layers) Add Profile...', detail: 'An environment such as dev or staging', command: 'hurl.profile.add' },
            { label: '$(key) Set Secret...', detail: 'Stored in your OS keychain, never in git', command: 'hurl.setSecret' },
            { label: '$(globe) Add Cookie...', detail: 'Sent to its host from the next run on', command: 'hurl.cookies.add' },
            { label: '$(shield) Configure Auth...', detail: 'OAuth 2, API key, bearer, Basic and more', command: 'hurl.auth.configure' },
            sep('Scripts'),
            { label: '$(file-code) New Script Hook...', detail: 'JavaScript that runs before or after a request', command: 'hurl.script.new' },
            sep('Project'),
            { label: '$(new-folder) Create Hurl Project...', detail: 'A .hurl folder with settings, environments and an example', command: 'hurl.initProject' },
            { label: '$(github-action) Add CI Workflow...', detail: 'Run your requests on every push', command: 'hurl.addCi' }
        ];
        const pick = await vscode.window.showQuickPick(items, { title: 'Add to Hurl', placeHolder: 'What do you want to add?', matchOnDetail: true });
        if (pick?.command) {
            await vscode.commands.executeCommand(pick.command);
        }
    });

    reg('hurl.gettingStarted', () =>
        vscode.commands.executeCommand('workbench.action.openWalkthrough', `${context.extension.id}#gettingStarted`, false));

    reg('hurl.response.addAssert', (c?: ResponseValueContext) => insertIntoEntry('Asserts', () => responseAssert(c)));

    reg('hurl.response.captureValue', async (c?: ResponseValueContext) => {
        const name = await vscode.window.showInputBox({ title: 'Capture as variable', value: suggestedCaptureName(c), validateInput: (v) => (/^[A-Za-z_][A-Za-z0-9_-]*$/.test(v) ? undefined : 'Use letters, digits, - and _') });
        if (name) {
            await insertIntoEntry('Captures', () => `${name}: ${responseQuery(c)}`);
        }
    });

    const copyPath = async (p?: string) => {
        if (p) {
            await vscode.env.clipboard.writeText(p);
            vscode.window.setStatusBarMessage(`Copied ${p}`, 2000);
        }
    };
    reg('hurl.response.copyJsonPath', (c?: ResponseValueContext) => copyPath(c?.jsonPath));
    reg('hurl.response.copyXPath', (c?: ResponseValueContext) => copyPath(c?.xpath));

    reg('hurl.response.copyValue', async (c?: ResponseValueContext) => {
        // An object or array is read from the body: the tree doesn't carry its JSON.
        const v = c?.kind && c.jsonPath ? ResponsePanel.current()?.jsonValueAt(c.jsonPath) : contextValue(c);
        await vscode.env.clipboard.writeText(typeof v === 'string' ? v : JSON.stringify(v, null, 2));
    });

    reg('hurl.response.saveBody', () => ResponsePanel.current()?.saveBody());
    reg('hurl.response.openInEditor', () => ResponsePanel.current()?.openInEditor());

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

    return { store, secrets, profileFor: profile, profiles, tests };
}

/**
 * Sets the `hurl.workspaceHasHurl` context key, which shows the Hurl view and project
 * commands only where there is something for them to work on.
 */
function trackHurlPresence(context: vscode.ExtensionContext): void {
    let timer: NodeJS.Timeout | undefined;
    const update = async () => {
        const files = await findHurlFiles();
        const project = await vscode.workspace.findFiles('**/.hurl/**', '**/node_modules/**', 1);
        await vscode.commands.executeCommand('setContext', 'hurl.workspaceHasHurl', files.length > 0 || project.length > 0);
        // The walkthrough's "Create a project" step is done once one exists.
        await vscode.commands.executeCommand('setContext', 'hurl.hasProject', project.length > 0);
        // Folders that hold requests, at any depth, for "Run Folder" in the Explorer.
        const folders = new Set<string>();
        for (const f of files) {
            const top = vscode.workspace.getWorkspaceFolder(f)?.uri.fsPath;
            for (let dir = path.dirname(f.fsPath); top && dir.startsWith(top); dir = path.dirname(dir)) {
                if (folders.has(dir)) {
                    break;
                }
                folders.add(dir);
                if (dir === top) {
                    break;
                }
            }
        }
        await vscode.commands.executeCommand('setContext', 'hurl.foldersWithHurl', [...folders]);
    };
    const soon = () => {
        clearTimeout(timer);
        timer = setTimeout(() => void update(), 500);
    };
    const watcher = vscode.workspace.createFileSystemWatcher('**/{*.hurl,.hurl/**}', false, true, false);
    context.subscriptions.push(watcher, watcher.onDidCreate(soon), watcher.onDidDelete(soon), onFoldersChange(soon), vscode.workspace.onDidChangeWorkspaceFolders(soon), { dispose: () => clearTimeout(timer) });
    void update();
}
