import * as vscode from 'vscode';
import { registerMcpServers } from './mcp';
import { registerLmTools } from './lmTools';
import * as path from 'path';
import { ResponsePanel, setWebviewAssetRoot } from './response';
import { FormPanel, registerFormPanel } from './formPanel';
import type { RequestSchemas } from './formView';
import type { VariablesInfo } from './variablesModel';
import { registerSettingsPanel, SettingsPanel } from './settingsPanel';
import { registerVariablesPanel, VariablesPanel } from './variablesPanel';
import { describeSource, resolveTool, terminalPathDir, ToolCommand } from './server';
import { entryFailed, logEnv, projectRoot } from './run';
import { registerWorkflows, Workflows } from './workflows';
import { registerCurlPaste, registerExport, registerImportCurl } from './importCurl';
import { registerSnippetCompletions, showServerSnippets } from './snippetCompletions';
import { ensureTrusted, proxyEnv, RESTRICTED_MESSAGE } from './trust';
import {
    LanguageClient,
    LanguageClientOptions,
    ServerOptions
} from 'vscode-languageclient/node';

let client: LanguageClient | undefined;
/** Settles when the latest start of the language server ends, well or not. */
let lspStarted: Promise<boolean> = Promise.resolve(false);
let outputChannel: vscode.LogOutputChannel;
let extensionPath = '';
let workflows: Workflows;

function tool(mode: 'lsp' | 'dap' | 'run'): ToolCommand {
    return resolveTool(mode, extensionPath, vscode.workspace.getConfiguration('hurl'));
}

/** Returned from `activate` for integration tests and other extensions. */
export interface HurlExtensionApi {
    /** The most recent run started from the editor (Send, Run to Here, tests, notebooks). */
    lastRun(): import('./run').RunResult | undefined;
    /** The latest result of each request of `file` that the gutter shows: request line (1-based) → passed. */
    results(file: string): Record<number, boolean>;
    /** Stores a secret for the project that owns `file`, as "Hurl: Set Secret" does. */
    setSecret(file: string, name: string, value: string): Promise<void>;
    /** Names of the secrets stored for the project that owns `file`. */
    secretNames(file: string): Promise<string[]>;
    /** The Hurl profile active for the project that owns `file`. */
    profileFor(file: string): string | undefined;
    /** The Testing view's Hurl tree, one indented label per line (and its description), down to files. */
    testTree(): Promise<string>;
    /** The open request form: what it shows, and a change as the form makes it. */
    form(): { state: import('./formView').FormState; apply(op: import('./formModel').FormOp): Promise<boolean>; insertJson(): Promise<void> } | undefined;
    /** The open variable editor: what it shows, and a message as its page sends it. */
    variables(): { state: import('./variablesModel').VariablesState | undefined; send(m: import('./variablesView').VariablesMessage): Promise<void> } | undefined;
    /** The open settings page: what it shows, and a message as its page sends it. */
    settings(): { state: import('./settingsModel').SettingsState | undefined; send(m: import('./settingsView').SettingsMessage): Promise<void> } | undefined;
    /** Switches the current response panel to a tab (`body`, `redirects`, `tls`…), as a click on it does. */
    showResponseTab(tab: string): Promise<boolean>;
}

export async function activate(context: vscode.ExtensionContext): Promise<HurlExtensionApi> {
    extensionPath = context.extensionPath;
    setWebviewAssetRoot(context.extensionUri);
    // Extension and language server messages; requests and responses go to "Hurl".
    outputChannel = vscode.window.createOutputChannel('Hurl Language Server', { log: true });
    context.subscriptions.push(outputChannel);

    // Editor workflows first, so they work even if the language server fails to start.
    workflows = registerWorkflows(context, () => tool('run'), outputChannel);
    registerImportCurl(context, () => tool('run'));
    registerExport(context, () => tool('run'));
    context.subscriptions.push(registerCurlPaste(() => tool('run')));
    registerSnippetCompletions(context);
    const store = workflows.store;

    // VS Code's built-in dotenv language claims every file named .env by exact name,
    // which outranks our pattern. Take back only the ones inside a .hurl folder.
    claimHurlEnvFiles(context);

    // `hurl-tools` in the integrated terminal is the binary the extension uses.
    registerTerminalPath(context);

    // Start the language server without blocking activation: commands, tests and
    // CodeLens work without it, and a failure only shows a notification.
    lspStarted = startLanguageServer(context);

    // A new profile changes which values hovers and checks show.
    context.subscriptions.push(workflows.profiles.onDidChange((root) => {
        if (client?.isRunning()) {
            void client.sendNotification('hurl/activeProfile', { root, profile: workflows.profiles.forRoot(root) ?? null });
        }
    }));

    // The request form asks the language server which schemas fit a request.
    registerFormPanel(context, async (uri, line) =>
        client?.isRunning() ? client.sendRequest<RequestSchemas>('hurl/requestSchema', { uri: uri.toString(), line }) : undefined);

    // The variable editor asks it which value of each variable is in use.
    registerVariablesPanel(context, {
        source: async (root) => {
            await lspStarted;
            return client?.isRunning() ? client.sendRequest<VariablesInfo>('hurl/variables', { root }) : undefined;
        },
        secrets: workflows.secrets,
        profiles: workflows.profiles,
        onDidRun: store.onDidRecord
    });

    // Every setting of a project's .hurl/settings.json.
    registerSettingsPanel(context, { tool: () => tool('run'), profiles: workflows.profiles });

    // Register commands
    context.subscriptions.push(
        vscode.commands.registerCommand('hurl.runFileVerbose', () => runHurlFileInTerminal(true)),
        vscode.commands.registerCommand('hurl.formatFile', formatHurlFile),
        vscode.commands.registerCommand('hurl.restartLsp', () => restartLanguageServer(context))
    );

    // Register debug adapter
    context.subscriptions.push(
        vscode.debug.registerDebugAdapterDescriptorFactory('hurl', new HurlDebugAdapterFactory()),
        // Hook breakpoints: the adapter announces each hook with the inspector's address,
        // and VS Code's JavaScript debugger attaches to it as a child session.
        vscode.debug.registerDebugConfigurationProvider('hurl', {
            // F5 with no launch.json: debug the .hurl file in the editor.
            resolveDebugConfiguration: (_folder, config) => {
                if (!config.type && !config.request && !config.name) {
                    const doc = vscode.window.activeTextEditor?.document;
                    if (doc?.languageId !== 'hurl') {
                        return undefined;
                    }
                    config = { type: 'hurl', request: 'launch', name: 'Debug current .hurl file', program: doc.uri.fsPath };
                }
                return { ...config, scriptDebugging: 'event' };
            }
        }),
        // Listed under Run and Debug without a launch.json.
        vscode.debug.registerDebugConfigurationProvider('hurl', {
            provideDebugConfigurations: () => [
                { type: 'hurl', request: 'launch', name: 'Debug current .hurl file', program: '${file}' }
            ]
        }, vscode.DebugConfigurationProviderTriggerKind.Dynamic),
        vscode.debug.onDidReceiveDebugSessionCustomEvent((e) => {
            if (e.session.type === 'hurl' && e.event === 'hurlScriptDebug') {
                void attachScriptDebugger(e.session, e.body as { name?: string; websocketAddress?: string });
            }
        })
    );

    // `hurl-tools mcp` for VS Code's agents, one server per workspace folder.
    registerMcpServers(context, (root) => workflows.secrets.env(root));
    registerLmTools(context, workflows.store, (file) => workflows.profileFor(file));

    // Register task provider
    context.subscriptions.push(
        vscode.tasks.registerTaskProvider('hurl', new HurlTaskProvider())
    );

    outputChannel.appendLine('Hurl extension activated');
    return {
        lastRun: () => store.last,
        results: (file) => Object.fromEntries([...(store.forFile(file) ?? new Map()).entries()].map(([line, e]) => [line, !entryFailed(e)])),
        setSecret: (file, name, value) => workflows.secrets.store(projectRoot(file), name, value),
        secretNames: async (file) => Object.keys(await workflows.secrets.all(projectRoot(file))),
        profileFor: (file) => workflows.profileFor(file),
        testTree: () => workflows.tests.tree(),
        form: () => {
            const p = FormPanel.active;
            return p ? { state: p.state(), apply: (op) => p.apply(op), insertJson: () => p.insertJson() } : undefined;
        },
        variables: () => {
            const p = VariablesPanel.active;
            return p ? { state: p.state(), send: (m) => p.handle(m) } : undefined;
        },
        settings: () => {
            const p = SettingsPanel.active;
            return p ? { state: p.state(), send: (m) => p.handle(m) } : undefined;
        },
        showResponseTab: async (tab) => (await ResponsePanel.current()?.showTab(tab)) ?? false
    };
}

/**
 * Puts the folder of the extension's hurl-tools on the integrated terminal's PATH (in
 * front, so it wins over another install), unless `hurl.terminal.addToPath` is off. VS Code
 * applies it to new terminals and offers to relaunch open ones.
 */
function registerTerminalPath(context: vscode.ExtensionContext): void {
    const update = () => {
        const env = context.environmentVariableCollection;
        const config = vscode.workspace.getConfiguration('hurl');
        const binary = tool('run');
        // A folder's own settings may pick the binary the extension runs once the folder is
        // trusted, but not what every command typed in the terminal finds first.
        const fromFolder = binary.source === 'setting' && (() => {
            const i = config.inspect<string>('server.path');
            return !!(i?.workspaceValue?.trim() || i?.workspaceFolderValue?.trim());
        })();
        const dir = fromFolder ? undefined : terminalPathDir(binary);
        const enabled = config.get<boolean>('terminal.addToPath', true);
        env.clear();
        if (!enabled || !dir) {
            return;
        }
        env.description = new vscode.MarkdownString(`Puts \`hurl-tools\` (${describeSource(binary)}) on \`PATH\`. Turn off with \`hurl.terminal.addToPath\`.`);
        // Also once the shell's own startup files have run: many put ~/.local/bin or another
        // folder in front again, and with it an older hurl-tools.
        env.prepend('PATH', dir + path.delimiter, { applyAtProcessCreation: true, applyAtShellIntegration: true });
    };
    update();
    context.subscriptions.push(vscode.workspace.onDidChangeConfiguration((e) => {
        if (e.affectsConfiguration('hurl.terminal.addToPath') || e.affectsConfiguration('hurl.server.path')) {
            update();
        }
    }));
}

export function deactivate(): Thenable<void> | undefined {
    if (!client) {
        return undefined;
    }
    return client.stop();
}

const HURL_ENV_FILE = /[\\/]\.hurl[\\/]\.env(\.[^\\/]*)?$/;

function claimHurlEnvFiles(context: vscode.ExtensionContext): void {
    const claim = (doc: vscode.TextDocument) => {
        if (doc.uri.scheme === 'file' && doc.languageId !== 'hurl-env' && HURL_ENV_FILE.test(doc.uri.fsPath)) {
            void vscode.languages.setTextDocumentLanguage(doc, 'hurl-env');
        }
    };
    vscode.workspace.textDocuments.forEach(claim);
    context.subscriptions.push(vscode.workspace.onDidOpenTextDocument(claim));
}

/** Starts the language server; false (after telling the user) if it could not start. */
async function startLanguageServer(_context: vscode.ExtensionContext): Promise<boolean> {
    const lsp = tool('lsp');
    outputChannel.appendLine(`Starting language server from ${describeSource(lsp)}`);

    const serverOptions: ServerOptions = {
        // No transport option: the client then talks over stdio without adding --stdio.
        run: { command: lsp.command, args: lsp.args, options: { env: { ...process.env, ...logEnv() } } },
        debug: { command: lsp.command, args: lsp.args, options: { env: { ...process.env, ...logEnv() } } }
    };

    const clientOptions: LanguageClientOptions = {
        // Run results go to Problems from the extension (source "hurl", code "run");
        // the server's copy from the cache would list each failure twice.
        // Hovers and checks use the values of the profile each project runs with.
        // clientCodeActions: this extension has its own folding and quick fixes.
        initializationOptions: { runDiagnostics: false, clientCodeActions: true, activeProfiles: workflows.profiles.all() },
        documentSelector: [
            { scheme: 'file', language: 'hurl' },
            { scheme: 'file', language: 'hurl-env' }
        ],
        synchronize: {
            fileEvents: [
                vscode.workspace.createFileSystemWatcher('**/*.hurl'),
                vscode.workspace.createFileSystemWatcher('**/.hurl/settings.json'),
                vscode.workspace.createFileSystemWatcher('**/.hurl/.env*')
            ]
        },
        outputChannel,
        middleware: {
            // The extension draws its own CodeLens (Send, Run to here, Debug, last result);
            // the server's lenses are for editors without one, so drop them here.
            provideCodeLenses: () => [],
            provideCompletionItem: async (document, position, context, token, next) =>
                showServerSnippets(await next(document, position, context, token))
        }
    };

    client = new LanguageClient(
        'hurl-lsp',
        'Hurl Language Server',
        serverOptions,
        clientOptions
    );

    try {
        await client.start();
        outputChannel.appendLine('Hurl language server started');
        return true;
    } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        outputChannel.appendLine(`Failed to start language server: ${message}`);
        // Not awaited: Restart must not wait for the user to dismiss this.
        void vscode.window.showErrorMessage(
            `Hurl language server failed to start from ${describeSource(lsp)}: ${message}`,
            'Open Settings',
            'Show Log'
        ).then((choice) => {
            if (choice === 'Open Settings') {
                void vscode.commands.executeCommand('workbench.action.openSettings', 'hurl.server.path');
            } else if (choice === 'Show Log') {
                outputChannel.show();
            }
        });
        return false;
    }
}

async function restartLanguageServer(context: vscode.ExtensionContext): Promise<void> {
    const old = client;
    client = undefined;
    if (old) {
        // A client whose start failed (wrong server path, crash) throws on stop();
        // it holds nothing to stop, so drop it and start a fresh one.
        try {
            await old.stop();
        } catch (error) {
            outputChannel.appendLine(`Stopping the language server: ${error instanceof Error ? error.message : String(error)}`);
        }
        try {
            await old.dispose();
        } catch {
            // Already stopped.
        }
    }
    lspStarted = startLanguageServer(context);
    if (await lspStarted) {
        vscode.window.setStatusBarMessage('$(check) Hurl language server restarted', 3000);
    }
}

/** Runs the active file in a terminal task, printing Hurl's own (verbose) output. */
async function runHurlFileInTerminal(verbose: boolean): Promise<void> {
    const editor = vscode.window.activeTextEditor;
    if (!editor || editor.document.languageId !== 'hurl') {
        vscode.window.showWarningMessage('Open a .hurl file first.');
        return;
    }
    if (!(await ensureTrusted())) {
        return;
    }
    await editor.document.save();
    const file = editor.document.fileName;
    const profile = workflows.profileFor(file);
    await vscode.tasks.executeTask(await createRunTask({ type: 'hurl', file, verbose, profile }, path.basename(file)));
}

interface HurlTaskDefinition extends vscode.TaskDefinition {
    file: string;
    profile?: string;
    verbose?: boolean;
}

/** Builds a task that runs a file through `hurl-tools run`, without shell quoting. */
async function createRunTask(definition: HurlTaskDefinition, name: string): Promise<vscode.Task> {
    const runner = tool('run');
    const args = [...runner.args];
    if (definition.verbose) {
        args.push('--verbose');
    }
    if (definition.profile) {
        args.push('--profile', definition.profile);
    }
    args.push(definition.file);

    // Run from the project that owns the file (nearest .hurl/), so a project at the
    // workspace root or nested in a monorepo both work.
    const cwd = projectRoot(definition.file);
    const task = new vscode.Task(
        definition,
        vscode.TaskScope.Workspace,
        name,
        'hurl',
        // Secrets arrive as HURL_SECRET_* so Hurl redacts them in the terminal.
        new vscode.ProcessExecution(runner.command, args, { cwd, env: await secretEnvFor(cwd) }),
        '$hurl'
    );
    task.presentationOptions = { reveal: vscode.TaskRevealKind.Always, clear: true };
    return task;
}

async function formatHurlFile(): Promise<void> {
    const editor = vscode.window.activeTextEditor;
    if (!editor || editor.document.languageId !== 'hurl') {
        vscode.window.showWarningMessage('No active Hurl file');
        return;
    }

    await vscode.commands.executeCommand('editor.action.formatDocument');
}

/** Only the extension's additions (secrets), so a task does not copy the whole environment. */
async function secretEnvFor(root: string): Promise<Record<string, string>> {
    return { ...proxyEnv(), ...(workflows ? await workflows.secrets.env(root) : {}) };
}

/** Attaches VS Code's JavaScript debugger to a hook that waits for it. */
async function attachScriptDebugger(parent: vscode.DebugSession, body: { name?: string; websocketAddress?: string }): Promise<void> {
    if (!body.websocketAddress) {
        return;
    }
    const ok = await vscode.debug.startDebugging(
        parent.workspaceFolder,
        {
            type: 'pwa-node',
            request: 'attach',
            name: body.name ?? 'Hurl script',
            websocketAddress: body.websocketAddress,
            continueOnAttach: true,
            // Stepping past the end of a script goes on, not into the code that runs it.
            skipFiles: ['<node_internals>/**', 'hurl:*', '**/__hurl_hook__.js']
        },
        { parentSession: parent, compact: true, lifecycleManagedByParent: true }
    );
    if (!ok) {
        outputChannel.appendLine(`Could not attach the JavaScript debugger to ${body.name}`);
    }
}

class HurlDebugAdapterFactory implements vscode.DebugAdapterDescriptorFactory {
    async createDebugAdapterDescriptor(
        session: vscode.DebugSession,
        _executable: vscode.DebugAdapterExecutable | undefined
    ): Promise<vscode.DebugAdapterDescriptor> {
        if (!(await ensureTrusted())) {
            throw new Error(RESTRICTED_MESSAGE);
        }
        const dap = tool('dap');
        outputChannel.appendLine(`Starting debug adapter from ${describeSource(dap)}`);
        const program = typeof session.configuration.program === 'string' ? session.configuration.program : undefined;
        const root = program && path.isAbsolute(program) ? projectRoot(program) : session.workspaceFolder?.uri.fsPath;
        // Merged into the adapter's environment; its Hurl child inherits them.
        const env = { ...logEnv(), ...(root ? await secretEnvFor(root) : {}) };
        return new vscode.DebugAdapterExecutable(dap.command, dap.args, Object.keys(env).length ? { env } : undefined);
    }
}

class HurlTaskProvider implements vscode.TaskProvider {
    static readonly TaskType = 'hurl';

    provideTasks(): vscode.Task[] {
        return [];
    }

    resolveTask(task: vscode.Task): Promise<vscode.Task> | undefined {
        const definition = task.definition as HurlTaskDefinition;
        if (definition.type === HurlTaskProvider.TaskType && definition.file) {
            return createRunTask(definition, task.name);
        }
        return undefined;
    }
}
