import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { projectRoot } from './run';

const KEY = 'hurl.activeProfile';

/** Reads profile names from `.hurl/settings.json` (or the older `hurl.settings.json`). */
export function readProfiles(root: string): string[] {
    for (const candidate of [path.join(root, '.hurl', 'settings.json'), path.join(root, 'hurl.settings.json')]) {
        try {
            const json = JSON.parse(fs.readFileSync(candidate, 'utf8')) as { profiles?: Record<string, unknown> };
            return Object.keys(json.profiles ?? {});
        } catch {
            // Missing or invalid: try the next location.
        }
    }
    return [];
}

/** Status bar picker for the active profile; runs, tests and notebooks use it. */
export class ProfilePicker implements vscode.Disposable {
    private readonly item = vscode.window.createStatusBarItem('hurl.profile', vscode.StatusBarAlignment.Left, 50);
    private readonly subs: vscode.Disposable[] = [];

    constructor(private readonly state: vscode.Memento) {
        this.item.name = 'Hurl Profile';
        this.item.command = 'hurl.selectProfile';
        this.subs.push(
            vscode.window.onDidChangeActiveTextEditor(() => this.update()),
            vscode.commands.registerCommand('hurl.selectProfile', () => this.pick())
        );
        this.update();
    }

    get active(): string | undefined {
        return this.state.get<string>(KEY) || undefined;
    }

    private root(): string | undefined {
        const file = vscode.window.activeTextEditor?.document.uri;
        if (file?.scheme === 'file') {
            return projectRoot(file.fsPath);
        }
        return vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    }

    private update(): void {
        const doc = vscode.window.activeTextEditor?.document;
        const relevant = doc?.languageId === 'hurl' || vscode.window.activeNotebookEditor?.notebook.notebookType === 'hurl-notebook';
        if (!relevant && !this.active) {
            this.item.hide();
            return;
        }
        this.item.text = `$(server-environment) ${this.active ?? 'No profile'}`;
        this.item.tooltip = 'Hurl profile from .hurl/settings.json, used for runs, tests and notebooks. Click to change.';
        this.item.show();
    }

    async pick(): Promise<void> {
        const root = this.root();
        const names = root ? readProfiles(root) : [];
        const items: (vscode.QuickPickItem & { value?: string })[] = [
            { label: '$(circle-slash) No profile', value: undefined, description: 'Use base settings only' },
            ...names.map((n) => ({ label: n, value: n, description: n === this.active ? 'active' : undefined }))
        ];
        if (names.length === 0) {
            items.push({ label: '$(add) Add profiles in .hurl/settings.json', value: '__open__' });
        }
        const choice = await vscode.window.showQuickPick(items, { title: 'Hurl profile', placeHolder: this.active ?? 'No profile' });
        if (!choice) {
            return;
        }
        if (choice.value === '__open__') {
            if (root) {
                const file = vscode.Uri.file(path.join(root, '.hurl', 'settings.json'));
                await vscode.window.showTextDocument(file).then(undefined, () => vscode.window.showInformationMessage('Run "Hurl: Initialize Project" to create .hurl/settings.json.'));
            }
            return;
        }
        await this.state.update(KEY, choice.value);
        this.update();
    }

    dispose(): void {
        this.item.dispose();
        this.subs.forEach((s) => s.dispose());
    }
}
