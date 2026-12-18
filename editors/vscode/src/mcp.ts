/**
 * Offers `hurl-tools mcp` to VS Code's agents (Copilot agent mode and other chat
 * extensions) as an MCP server for each workspace folder, using the same binary as the
 * language server. Nothing to install or configure; `hurl.mcp.enabled` turns it off.
 * The server itself enforces what agents may do (`"mcp"` in .hurl/settings.json).
 *
 * The MCP API arrived in VS Code 1.101; on older versions this does nothing.
 */
import * as path from 'path';
import * as vscode from 'vscode';
import { logEnv } from './run';
import { MCP_PROVIDER_ID, mcpCommand, mcpServerSpecs } from './mcpModel';

/** VS Code's MCP API, when this VS Code has it. */
interface McpApi {
    registerMcpServerDefinitionProvider(
        id: string,
        provider: {
            onDidChangeMcpServerDefinitions?: vscode.Event<void>;
            provideMcpServerDefinitions(): unknown[] | Thenable<unknown[]>;
        }
    ): vscode.Disposable;
}
type StdioDefinitionCtor = new (
    label: string,
    command: string,
    args?: string[],
    env?: Record<string, string | number | null>,
    version?: string
) => { cwd?: vscode.Uri };

export function registerMcpServers(
    context: vscode.ExtensionContext,
    secretEnv: (root: string) => Promise<Record<string, string>>
): void {
    const lm = (vscode as unknown as { lm?: Partial<McpApi> }).lm;
    const Definition = (vscode as unknown as { McpStdioServerDefinition?: StdioDefinitionCtor }).McpStdioServerDefinition;
    if (!lm?.registerMcpServerDefinitionProvider || !Definition) {
        return;
    }
    const changed = new vscode.EventEmitter<void>();
    context.subscriptions.push(
        changed,
        vscode.workspace.onDidChangeWorkspaceFolders(() => changed.fire()),
        vscode.workspace.onDidGrantWorkspaceTrust(() => changed.fire()),
        vscode.workspace.onDidChangeConfiguration((e) => {
            if (e.affectsConfiguration('hurl.mcp.enabled') || e.affectsConfiguration('hurl.server.path')) {
                changed.fire();
            }
        }),
        lm.registerMcpServerDefinitionProvider(MCP_PROVIDER_ID, {
            onDidChangeMcpServerDefinitions: changed.event,
            provideMcpServerDefinitions: async () => {
                const config = vscode.workspace.getConfiguration('hurl');
                // Restricted Mode: a .hurl file can send local files to any host, so agents
                // get no server until the folder is trusted.
                if (!config.get<boolean>('mcp.enabled', true) || !vscode.workspace.isTrusted) {
                    return [];
                }
                const command = mcpCommand(context.extensionPath, config);
                const folders = (vscode.workspace.workspaceFolders ?? []).map((f) => ({ name: f.name, fsPath: f.uri.fsPath }));
                const version = String((context.extension.packageJSON as { version?: string }).version ?? '');
                return Promise.all(
                    mcpServerSpecs(folders, command).map(async (spec) => {
                        const env = { ...logEnv(), ...(await secretEnv(spec.cwd)) };
                        const def = new Definition(spec.label, spec.command, spec.args, env, version);
                        def.cwd = vscode.Uri.file(path.resolve(spec.cwd));
                        return def;
                    })
                );
            }
        })
    );
}
