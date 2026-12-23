import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { newRequestTemplate } from './project';
import { projectRoot } from './run';
import { findProjects } from './sidebar';

/**
 * Scratch requests: try something without naming a file first. They are real files, so
 * Send, completion, variables and history all work, but in `.hurl/cache/`, which Git
 * ignores (the same `scratch.hurl` as Neovim's `:Hurl scratch`). Without a project they
 * live in the extension's own storage, so the folder that is open stays as it is.
 */
export class Scratch {
    constructor(private readonly storage: vscode.Uri) {}

    private async folder(): Promise<string> {
        const active = vscode.window.activeTextEditor?.document.uri;
        const roots = [
            ...(active?.scheme === 'file' ? [projectRoot(active.fsPath)] : []),
            ...(await findProjects())
        ];
        const root = roots.find((r) => fs.existsSync(path.join(r, '.hurl')));
        return root ? path.join(root, '.hurl', 'cache') : path.join(this.storage.fsPath, 'scratch');
    }

    /** Opens the scratch file, made with a first request when there is none. */
    async open(): Promise<void> {
        const dir = await this.folder();
        const file = path.join(dir, 'scratch.hurl');
        if (!fs.existsSync(file)) {
            fs.mkdirSync(dir, { recursive: true });
            fs.writeFileSync(file, newRequestTemplate(projectRoot(file)));
        }
        await vscode.window.showTextDocument(vscode.Uri.file(file));
    }

    /** Adds `text` to the end of the scratch file and shows it there. */
    async add(text: string): Promise<void> {
        const dir = await this.folder();
        fs.mkdirSync(dir, { recursive: true });
        const uri = vscode.Uri.file(path.join(dir, 'scratch.hurl'));
        if (!fs.existsSync(uri.fsPath)) {
            fs.writeFileSync(uri.fsPath, '');
        }
        const doc = await vscode.workspace.openTextDocument(uri);
        const editor = await vscode.window.showTextDocument(doc);
        const before = doc.getText().trimEnd();
        const from = before ? doc.positionAt(before.length) : new vscode.Position(0, 0);
        const lead = before ? '\n\n' : '';
        await editor.edit((b) => b.replace(new vscode.Range(from, doc.lineAt(doc.lineCount - 1).range.end), `${lead}${text.trimEnd()}\n`));
        const at = new vscode.Position(before ? from.line + 2 : 0, 0);
        editor.selection = new vscode.Selection(at, at);
        editor.revealRange(new vscode.Range(at, at), vscode.TextEditorRevealType.InCenterIfOutsideViewport);
    }

    /**
     * Moves the active unsaved Hurl tab to a scratch file of its own, with the cursor where
     * it was, so its requests can be sent without choosing a name. False when the active
     * editor is something else.
     */
    async adoptUntitled(): Promise<boolean> {
        const editor = vscode.window.activeTextEditor;
        if (!editor || editor.document.languageId !== 'hurl' || !editor.document.isUntitled) {
            return false;
        }
        const { selection, viewColumn } = editor;
        const dir = await this.folder();
        fs.mkdirSync(dir, { recursive: true });
        let file = path.join(dir, 'scratch.hurl');
        for (let n = 2; fs.existsSync(file); n++) {
            file = path.join(dir, `scratch-${n}.hurl`);
        }
        // Written before the tab closes: the text is never only in memory.
        fs.writeFileSync(file, editor.document.getText(), { flag: 'wx' });
        await vscode.commands.executeCommand('workbench.action.revertAndCloseActiveEditor');
        await vscode.window.showTextDocument(vscode.Uri.file(file), { selection, viewColumn, preview: false });
        void vscode.window.setStatusBarMessage(`Kept as ${path.basename(file)} in ${path.basename(path.dirname(dir)) === '.hurl' ? '.hurl/cache' : "Hurl's own storage"}. Save As puts it in your project`, 8000);
        return true;
    }
}
