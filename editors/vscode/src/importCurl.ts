import { execFile } from 'child_process';
import * as vscode from 'vscode';
import { tidyImportedCurl } from './curlTidy';
import { curlImportContext } from './project';
import { projectRoot } from './run';
import { ToolCommand } from './server';

/** Looks like one or more cURL command lines (after an optional `$ ` prompt). */
export function looksLikeCurl(text: string): boolean {
    return /^\s*(\$\s+)?curl(\.exe)?\s/.test(text);
}

/** Runs `hurl-tools import curl` (hurlfmt's converter) on `text`. */
export function curlToHurl(tool: ToolCommand, text: string): Promise<string> {
    return runTool(tool, ['import', 'curl', '-'], text);
}

/** Runs `hurl-tools <args>` with `text` on stdin; rejects with the first line of its error. */
function runTool(tool: ToolCommand, args: string[], text: string): Promise<string> {
    const command = tool.source === 'legacy-setting' ? 'hurl-tools' : tool.command;
    return new Promise((resolve, reject) => {
        const child = execFile(command, args, { maxBuffer: 16 * 1024 * 1024, windowsHide: true }, (err, stdout, stderr) => {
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
        // In a project: its base URL as {{host}}, no option its settings already set.
        const file = editor?.document.languageId === 'hurl' && editor.document.uri.scheme === 'file'
            ? editor.document.uri.fsPath
            : vscode.workspace.workspaceFolders?.[0] && vscode.Uri.joinPath(vscode.workspace.workspaceFolders[0].uri, 'new.hurl').fsPath;
        hurl = tidyImportedCurl(hurl, file ? curlImportContext(projectRoot(file)) : { urls: {}, followsRedirects: false });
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

/**
 * Hurl: Export File as JSON / HTML. Opens hurlfmt's JSON model of the .hurl file (for other
 * tools to read) or its highlighted HTML page (to publish) in a new editor, ready to save.
 */
export function registerExport(context: vscode.ExtensionContext, tool: () => ToolCommand): void {
    const exportAs = (format: 'json' | 'html') => async (uri?: vscode.Uri) => {
        const doc = uri instanceof vscode.Uri
            ? await vscode.workspace.openTextDocument(uri)
            : vscode.window.activeTextEditor?.document;
        if (!doc || doc.languageId !== 'hurl') {
            void vscode.window.showInformationMessage('Open a .hurl file to export it.');
            return;
        }
        let out: string;
        try {
            out = await runTool(tool(), ['export', format, ...(format === 'html' ? ['--standalone'] : []), '-'], doc.getText());
        } catch (e) {
            void vscode.window.showErrorMessage(`Couldn't export ${doc.uri.path.split('/').pop()}: ${(e as Error).message}`);
            return;
        }
        if (format === 'json') {
            try {
                out = JSON.stringify(JSON.parse(out), null, 2) + '\n';
            } catch {
                // Keep hurlfmt's text as is.
            }
        }
        const shown = await vscode.workspace.openTextDocument({ language: format, content: out });
        await vscode.window.showTextDocument(shown, { preview: false });
    };
    context.subscriptions.push(
        vscode.commands.registerCommand('hurl.exportJson', exportAs('json')),
        vscode.commands.registerCommand('hurl.exportHtml', exportAs('html'))
    );
}
