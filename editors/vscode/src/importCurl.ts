import { execFile } from 'child_process';
import * as vscode from 'vscode';
import { ToolCommand } from './server';

/** Looks like one or more cURL command lines (after an optional `$ ` prompt). */
export function looksLikeCurl(text: string): boolean {
    return /^\s*(\$\s+)?curl(\.exe)?\s/.test(text);
}

/** Runs `hurl-tools import curl` (hurlfmt's converter) on `text`. */
export function curlToHurl(tool: ToolCommand, text: string): Promise<string> {
    const command = tool.source === 'legacy-setting' ? 'hurl-tools' : tool.command;
    return new Promise((resolve, reject) => {
        const child = execFile(command, ['import', 'curl', '-'], { maxBuffer: 16 * 1024 * 1024, windowsHide: true }, (err, stdout, stderr) => {
            if (err) {
                const msg = String(stderr || err.message).replace(/^error:\s*/i, '').trim();
                reject(new Error(msg.split('\n')[0]));
            } else {
                resolve(String(stdout));
            }
        });
        child.stdin?.end(text);
    });
}

/**
 * Hurl: Paste cURL as Hurl. Converts the cURL command on the clipboard (a browser's "Copy as
 * cURL", a docs snippet) to a Hurl request at the cursor, or in a new .hurl file. Asks for
 * the command when the clipboard holds none.
 */
export function registerImportCurl(context: vscode.ExtensionContext, tool: () => ToolCommand): void {
    context.subscriptions.push(vscode.commands.registerCommand('hurl.pasteCurl', async (given?: string) => {
        let text = typeof given === 'string' ? given : await vscode.env.clipboard.readText();
        if (!looksLikeCurl(text)) {
            const typed = await vscode.window.showInputBox({
                title: 'Paste cURL as Hurl',
                prompt: 'The clipboard holds no cURL command. Paste one here.',
                placeHolder: "curl -X POST https://api.example.com/users -H 'Content-Type: application/json' -d '{\"name\":\"Ada\"}'",
                ignoreFocusOut: true,
            });
            if (!typed) {
                return;
            }
            text = typed;
        }
        let hurl: string;
        try {
            hurl = await curlToHurl(tool(), text);
        } catch (e) {
            void vscode.window.showErrorMessage(`Couldn't convert the cURL command: ${(e as Error).message}`);
            return;
        }
        const editor = vscode.window.activeTextEditor;
        if (editor && editor.document.languageId === 'hurl') {
            const at = editor.selection.active;
            const lineText = editor.document.lineAt(at.line).text;
            // Keep requests apart: a blank line before and after when inserted mid-file.
            const before = at.line > 0 && lineText.trim() === '' && editor.document.lineAt(at.line - 1).text.trim() !== '' ? '\n' : '';
            const prefix = lineText.trim() === '' ? before : '\n\n';
            await editor.edit((b) => b.replace(editor.selection, `${prefix}${hurl.trimEnd()}\n`));
        } else {
            const doc = await vscode.workspace.openTextDocument({ language: 'hurl', content: hurl });
            await vscode.window.showTextDocument(doc);
        }
        vscode.window.setStatusBarMessage('Pasted cURL as Hurl', 2000);
    }));
}
