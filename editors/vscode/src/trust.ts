import * as vscode from 'vscode';
import { proxyEnvFrom } from './project';

/**
 * Restricted Mode: a .hurl file can send local files (`file,` bodies) to any host and
 * run scripts, so nothing runs until the folder is trusted. Editing, IntelliSense,
 * diagnostics and formatting keep working.
 */
export const RESTRICTED_MESSAGE =
    'Hurl requests and scripts do not run in Restricted Mode: a .hurl file can send local files to any server. Trust this folder to run them.';

/** True when runs are allowed; otherwise explains why and offers to manage trust. */
export async function ensureTrusted(): Promise<boolean> {
    if (vscode.workspace.isTrusted) {
        return true;
    }
    const manage = 'Manage Workspace Trust';
    void vscode.window.showWarningMessage(RESTRICTED_MESSAGE, manage).then((choice) => {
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
