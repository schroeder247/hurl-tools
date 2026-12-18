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
import { proxyEnv } from './trust';
import { MCP_PROVIDER_ID, mcpCommand, mcpServerSpecs } from './mcpModel';

/** VS Code's MCP API, when this VS Code has it. */
interface McpApi {
    registerMcpServerDefinitionProvider(id: string, provider: McpProvider): vscode.Disposable;
}
interface McpProvider {
    onDidChangeMcpServerDefinitions?: vscode.Event<void>;
    provideMcpServerDefinitions(): Promise<StdioDefinition[]>;
    resolveMcpServerDefinition(server: StdioDefinition): Promise<StdioDefinition>;
}
interface StdioDefinition {
    cwd?: vscode.Uri;
    env: Record<string, string | number | null>;
}
type StdioDefinitionCtor = new (
    label: string,
    command: string,
    args?: string[],
    env?: Record<string, string | number | null>,
    version?: string
) => StdioDefinition;

type SecretEnv = (root: string) => Promise<Record<string, string>>;

/** The servers offered to VS Code, or undefined when this VS Code has no MCP API. */
export function mcpProvider(
    context: Pick<vscode.ExtensionContext, 'extensionPath' | 'extension'>,
    secretEnv: SecretEnv
): McpProvider | undefined {
    const Definition = (vscode as unknown as { McpStdioServerDefinition?: StdioDefinitionCtor }).McpStdioServerDefinition;
    if (!Definition) {
        return undefined;
    }
    return {
        // VS Code saves what this returns in plain text in its workspace storage, so no
        // secrets here: they are added in resolveMcpServerDefinition.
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
            return mcpServerSpecs(folders, command).map((spec) => {
                const def = new Definition(spec.label, spec.command, spec.args, { ...logEnv() }, version);
                def.cwd = vscode.Uri.file(path.resolve(spec.cwd));
                return def;
            });
        },
        // Called each time a server starts; the result goes to the process and is not saved.
        // VS Code's proxy (`http.proxy`, which can hold credentials) goes here too: the
        // server's gate chains agent runs to it.
        resolveMcpServerDefinition: async (server) => {
            server.env = { ...server.env, ...proxyEnv() };
            if (server.cwd) {
                server.env = { ...server.env, ...(await secretEnv(server.cwd.fsPath)) };
            }
            return server;
        }
    };
}

export function registerMcpServers(context: vscode.ExtensionContext, secretEnv: SecretEnv): void {
    const lm = (vscode as unknown as { lm?: Partial<McpApi> }).lm;
    const provider = mcpProvider(context, secretEnv);
    if (!lm?.registerMcpServerDefinitionProvider || !provider) {
        return;
    }
    const changed = new vscode.EventEmitter<void>();
    context.subscriptions.push(
        changed,
        vscode.workspace.onDidChangeWorkspaceFolders(() => changed.fire()),
        vscode.workspace.onDidGrantWorkspaceTrust(() => changed.fire()),
        vscode.workspace.onDidChangeConfiguration((e) => {
            if (
                e.affectsConfiguration('hurl.mcp.enabled') ||
                e.affectsConfiguration('hurl.server.path') ||
                e.affectsConfiguration('http.proxy') ||
                e.affectsConfiguration('http.noProxy')
            ) {
                changed.fire();
            }
        }),
        lm.registerMcpServerDefinitionProvider(MCP_PROVIDER_ID, { ...provider, onDidChangeMcpServerDefinitions: changed.event })
    );
}
