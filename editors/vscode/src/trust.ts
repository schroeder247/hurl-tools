import * as vscode from 'vscode';
import { proxyEnvFrom } from './project';

/**
 * Restricted Mode: a .hurl file can send local files (`file,` bodies) to any host and
 * run scripts, so nothing runs until the folder is trusted. Editing, IntelliSense,
 * diagnostics and formatting keep working.
 */
export const RESTRICTED_MESSAGE =
    'Hurl requests and scripts do not run in Restricted Mode: a .hurl file can send local files to any server. Trust this folder to run them.';

/** API sync downloads from the servers a project's settings name, with the secrets they ask for. */
export const RESTRICTED_SYNC_MESSAGE =
    'API descriptions are not synced in Restricted Mode: the project chooses which servers to call, and can send them your secrets. Trust this folder to sync them.';

/** True when runs are allowed; otherwise explains why and offers to manage trust. */
export async function ensureTrusted(message = RESTRICTED_MESSAGE): Promise<boolean> {
    if (vscode.workspace.isTrusted) {
        return true;
    }
    const manage = 'Manage Workspace Trust';
    void vscode.window.showWarningMessage(message, manage).then((choice) => {
        if (choice === manage) {
            void vscode.commands.executeCommand('workbench.trust.manage');
        }
    });
    return false;
}

/** Proxy environment from the current VS Code settings. */
export function proxyEnv(): Record<string, string> {
    const http = vscode.workspace.getConfiguration('http');
    return proxyEnvFrom(
        { proxy: http.get<string>('proxy'), noProxy: http.get<string[]>('noProxy') },
        process.env
    );
}
