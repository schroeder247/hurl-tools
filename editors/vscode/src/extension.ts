import * as vscode from 'vscode';
import * as path from 'path';
import {
    LanguageClient,
    LanguageClientOptions,
    ServerOptions,
    TransportKind
} from 'vscode-languageclient/node';

let client: LanguageClient | undefined;
let outputChannel: vscode.OutputChannel;

export async function activate(context: vscode.ExtensionContext): Promise<void> {
    outputChannel = vscode.window.createOutputChannel('Hurl');
    context.subscriptions.push(outputChannel);

    // Start LSP
    await startLanguageServer(context);

    // Register commands
    context.subscriptions.push(
        vscode.commands.registerCommand('hurl.runFile', () => runHurlFile(false)),
        vscode.commands.registerCommand('hurl.runFileVerbose', () => runHurlFile(true)),
        vscode.commands.registerCommand('hurl.runFileWithProfile', runHurlFileWithProfile),
        vscode.commands.registerCommand('hurl.formatFile', formatHurlFile),
        vscode.commands.registerCommand('hurl.restartLsp', () => restartLanguageServer(context))
    );

    // Register debug adapter
    context.subscriptions.push(
        vscode.debug.registerDebugAdapterDescriptorFactory('hurl', new HurlDebugAdapterFactory())
    );

    // Register task provider
    context.subscriptions.push(
        vscode.tasks.registerTaskProvider('hurl', new HurlTaskProvider())
    );

    outputChannel.appendLine('Hurl extension activated');
}

export function deactivate(): Thenable<void> | undefined {
    if (!client) {
        return undefined;
    }
    return client.stop();
}

async function startLanguageServer(context: vscode.ExtensionContext): Promise<void> {
    const config = vscode.workspace.getConfiguration('hurl');
    const lspPath = config.get<string>('lsp.path') || 'hurl-lsp';

    const serverOptions: ServerOptions = {
        run: { command: lspPath, transport: TransportKind.stdio },
        debug: { command: lspPath, transport: TransportKind.stdio }
    };

    const clientOptions: LanguageClientOptions = {
        documentSelector: [
            { scheme: 'file', language: 'hurl' },
            { scheme: 'file', language: 'dotenv' }
        ],
        synchronize: {
            fileEvents: [
                vscode.workspace.createFileSystemWatcher('**/*.hurl'),
                vscode.workspace.createFileSystemWatcher('**/.env*'),
                vscode.workspace.createFileSystemWatcher('**/.hurl/settings.json'),
                vscode.workspace.createFileSystemWatcher('**/.hurl/.env*')
            ]
        },
        outputChannel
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
    } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        outputChannel.appendLine(`Failed to start language server: ${message}`);
        vscode.window.showErrorMessage(
            `Failed to start hurl-lsp. Install from: https://github.com/schroeder247/hurl-tools\n${message}`
        );
    }
}

async function restartLanguageServer(context: vscode.ExtensionContext): Promise<void> {
    if (client) {
        await client.stop();
        client = undefined;
    }
    await startLanguageServer(context);
    vscode.window.showInformationMessage('Hurl language server restarted');
}

async function runHurlFile(verbose: boolean): Promise<void> {
    const editor = vscode.window.activeTextEditor;
    if (!editor || editor.document.languageId !== 'hurl') {
        vscode.window.showWarningMessage('No active Hurl file');
        return;
    }

    await editor.document.save();
    const file = editor.document.fileName;
    const config = vscode.workspace.getConfiguration('hurl');
    const runnerPath = config.get<string>('runner.path') || 'hurl-runner';

    const args = verbose ? ['--verbose', file] : [file];

    const terminal = vscode.window.createTerminal({
        name: 'Hurl',
        cwd: path.dirname(file)
    });
    terminal.show();
    terminal.sendText(`${runnerPath} ${args.join(' ')}`);
}

async function runHurlFileWithProfile(): Promise<void> {
    const editor = vscode.window.activeTextEditor;
    if (!editor || editor.document.languageId !== 'hurl') {
        vscode.window.showWarningMessage('No active Hurl file');
        return;
    }

    const profile = await vscode.window.showInputBox({
        prompt: 'Enter profile name',
        placeHolder: 'dev, staging, prod'
    });

    if (!profile) {
        return;
    }

    await editor.document.save();
    const file = editor.document.fileName;
    const config = vscode.workspace.getConfiguration('hurl');
    const runnerPath = config.get<string>('runner.path') || 'hurl-runner';

    const terminal = vscode.window.createTerminal({
        name: 'Hurl',
        cwd: path.dirname(file)
    });
    terminal.show();
    terminal.sendText(`${runnerPath} --profile ${profile} "${file}"`);
}

async function formatHurlFile(): Promise<void> {
    const editor = vscode.window.activeTextEditor;
    if (!editor || editor.document.languageId !== 'hurl') {
        vscode.window.showWarningMessage('No active Hurl file');
        return;
    }

    await vscode.commands.executeCommand('editor.action.formatDocument');
}

class HurlDebugAdapterFactory implements vscode.DebugAdapterDescriptorFactory {
    createDebugAdapterDescriptor(
        _session: vscode.DebugSession,
        _executable: vscode.DebugAdapterExecutable | undefined
    ): vscode.ProviderResult<vscode.DebugAdapterDescriptor> {
        const config = vscode.workspace.getConfiguration('hurl');
        const dapPath = config.get<string>('dap.path') || 'hurl-dap';
        return new vscode.DebugAdapterExecutable(dapPath, []);
    }
}

class HurlTaskProvider implements vscode.TaskProvider {
    static readonly TaskType = 'hurl';

    provideTasks(): vscode.Task[] {
        return [];
    }

    resolveTask(task: vscode.Task): vscode.Task | undefined {
        const definition = task.definition;
        if (definition.type === HurlTaskProvider.TaskType && definition.file) {
            const config = vscode.workspace.getConfiguration('hurl');
            const runnerPath = config.get<string>('runner.path') || 'hurl-runner';

            const args: string[] = [];
            if (definition.verbose) {
                args.push('--verbose');
            }
            if (definition.profile) {
                args.push('--profile', definition.profile);
            }
            args.push(definition.file);

            return new vscode.Task(
                definition,
                vscode.TaskScope.Workspace,
                task.name,
                'hurl',
                new vscode.ShellExecution(runnerPath, args),
                '$hurl'
            );
        }
        return undefined;
    }
}
