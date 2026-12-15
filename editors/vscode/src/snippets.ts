import * as vscode from 'vscode';
import { opensVariable } from './typing';

/** Opens the suggestion list after `{{` in a Hurl file. Snippets themselves are contributed in package.json. */
export function registerSnippets(): vscode.Disposable {
    return vscode.workspace.onDidChangeTextDocument((e) => {
        const ed = vscode.window.activeTextEditor;
        if (!ed || e.document !== ed.document || e.document.languageId !== 'hurl' || e.contentChanges.length !== 1) {
            return;
        }
        const change = e.contentChanges[0];
        const end = change.range.start.translate(0, change.text.length);
        // The cursor sits after `{{`, before any auto-closed `}}`.
        const line = e.document.lineAt(end.line).text;
        const cursor = change.text.replace(/\}+$/, '').length + change.range.start.character;
        if (opensVariable(line.slice(0, cursor), change.text)) {
            setTimeout(() => {
                if (vscode.window.activeTextEditor === ed) {
                    void vscode.commands.executeCommand('editor.action.triggerSuggest');
                }
            }, 0);
        }
    });
}
