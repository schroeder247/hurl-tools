import { execFile } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { projectLocation } from './project';
import { ToolCommand } from './server';

interface LocationPick extends vscode.QuickPickItem {
    sub: boolean;
}

/** Chooses the folder a project goes in: the one right-clicked, the only one open, or one the user picks. */
async function chooseFolder(uri?: vscode.Uri): Promise<string | undefined> {
    if (uri?.scheme === 'file') {
        return uri.fsPath;
    }
    const folders = vscode.workspace.workspaceFolders ?? [];
    if (folders.length === 1) {
        return folders[0].uri.fsPath;
    }
    if (folders.length > 1) {
        return (await vscode.window.showWorkspaceFolderPick({ placeHolder: 'Workspace folder for the Hurl project' }))?.uri.fsPath;
    }
    const picked = await vscode.window.showOpenDialog({ canSelectFolders: true, canSelectFiles: false, openLabel: 'Create Hurl Project Here' });
    return picked?.[0]?.fsPath;
}

/**
 * Creates a Hurl project (`.hurl/` with settings, env, schema and gitignore, plus an example)
 * at the root of a folder or in a subfolder of an existing repo, using `hurl-tools init`.
 */
export async function newProject(tool: () => ToolCommand, output: vscode.OutputChannel, uri?: vscode.Uri): Promise<void> {
    const folder = await chooseFolder(uri);
    if (!folder) {
        return;
    }

    const hasCode = fs.existsSync(folder) && fs.readdirSync(folder).some((n) => !n.startsWith('.'));
    const picks: LocationPick[] = [
        { label: `$(folder) ${path.basename(folder)}`, description: 'This folder', detail: 'A standalone API project, or Hurl at the root of this repo', sub: false },
        { label: '$(new-folder) In a subfolder…', description: 'e.g. api-tests', detail: 'Keeps Hurl files together inside an existing repo', sub: true }
    ];
    // Next to code, a subfolder keeps things apart; Hurl files that are already here stay put.
    if (hasCode && !(await hasHurlFiles(folder))) {
        picks.reverse();
    }
    const where = await vscode.window.showQuickPick(picks, { title: 'New Hurl Project: where?', placeHolder: folder });
    if (!where) {
        return;
    }
    let sub: string | undefined;
    if (where.sub) {
        sub = await vscode.window.showInputBox({
            title: 'New Hurl Project: subfolder',
            value: 'api-tests',
            validateInput: (v) => (v.trim() && !v.includes('..') ? undefined : 'Enter a folder name inside this folder')
        });
        if (!sub) {
            return;
        }
    }
    const dir = projectLocation(folder, sub);
    if (fs.existsSync(path.join(dir, '.hurl'))) {
        const open = await vscode.window.showInformationMessage(`${dir} is already a Hurl project.`, 'Open Settings');
        if (open) {
            await vscode.window.showTextDocument(vscode.Uri.file(path.join(dir, '.hurl', 'settings.json')));
        }
        return;
    }

    // Files that are already here have their own variables: init finds them, so nothing to ask.
    const adopting = await hasHurlFiles(dir);
    const url = adopting ? '' : await vscode.window.showInputBox({
        title: 'New Hurl Project: API base URL',
        prompt: 'Saved as {{host}} in .hurl/.env. With JSONPlaceholder you get a sample suite; with your own API, a first request to start from.',
        value: 'https://jsonplaceholder.typicode.com'
    });
    if (url === undefined) {
        return;
    }

    const t = tool();
    const command = t.source === 'legacy-setting' ? 'hurl-tools' : t.command;
    const ok = await new Promise<boolean>((resolve) => {
        execFile(command, adopting ? ['init', dir] : ['init', dir, '-u', url, '--examples'], (err, stdout, stderr) => {
            output.appendLine(`--- New Hurl project in ${dir}`);
            output.append(stdout);
            output.append(stderr);
            if (err) {
                output.appendLine(err.message);
            }
            resolve(!err);
        });
    });
    if (!ok) {
        const choice = await vscode.window.showErrorMessage('Could not create the Hurl project.', 'Show Log');
        if (choice) {
            output.show();
        }
        return;
    }

    const example = vscode.Uri.file(path.join(dir, 'example.hurl'));
    if (!adopting && fs.existsSync(example.fsPath)) {
        await vscode.window.showTextDocument(example);
    }
    if (adopting) {
        // What still needs a value is listed here.
        await vscode.window.showTextDocument(vscode.Uri.file(path.join(dir, '.hurl', '.env')));
    }
    if (!vscode.workspace.getWorkspaceFolder(vscode.Uri.file(dir))) {
        const choice = await vscode.window.showInformationMessage('Hurl project created. Open its folder?', 'Open Folder', 'Add to Workspace');
        if (choice === 'Open Folder') {
            await vscode.commands.executeCommand('vscode.openFolder', vscode.Uri.file(dir));
        } else if (choice === 'Add to Workspace') {
            vscode.workspace.updateWorkspaceFolders(vscode.workspace.workspaceFolders?.length ?? 0, 0, { uri: vscode.Uri.file(dir) });
        }
    } else {
        vscode.window.setStatusBarMessage('Hurl project created', 3000);
    }
}

async function hasHurlFiles(dir: string): Promise<boolean> {
    const found = await vscode.workspace.findFiles(new vscode.RelativePattern(vscode.Uri.file(dir), '**/*.hurl'), '**/node_modules/**', 1);
    return found.length > 0;
}
