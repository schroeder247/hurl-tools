/** Pure parts of the MCP server registration (see mcp.ts), unit-tested without VS Code. */
import * as fs from 'fs';
import type * as vscode from 'vscode';
import { bundledBinaryPath } from './server';

export const MCP_PROVIDER_ID = 'hurl.mcpServers';

/** What VS Code needs to start one server (pure, for tests). */
export interface McpServerSpec {
    label: string;
    command: string;
    args: string[];
    cwd: string;
}

/** The hurl-tools binary for the MCP server: `hurl.server.path`, the bundled one, or PATH. */
export function mcpCommand(
    extensionPath: string,
    config: Pick<vscode.WorkspaceConfiguration, 'get'>,
    exists: (p: string) => boolean = fs.existsSync
): string {
    const explicit = config.get<string>('server.path')?.trim();
    if (explicit) {
        return explicit;
    }
    const bundled = bundledBinaryPath(extensionPath);
    return exists(bundled) ? bundled : `hurl-tools${process.platform === 'win32' ? '.exe' : ''}`;
}

/** One server per workspace folder, labelled with the folder's name when there are several. */
export function mcpServerSpecs(folders: readonly { name: string; fsPath: string }[], command: string): McpServerSpec[] {
    return folders.map((f) => ({
        label: folders.length > 1 ? `Hurl (${f.name})` : 'Hurl',
        command,
        args: ['mcp', '--root', f.fsPath],
        cwd: f.fsPath
    }));
}

