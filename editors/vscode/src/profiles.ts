import * as path from 'path';
import * as vscode from 'vscode';
import { readSettings } from './project';
import { projectRoot } from './run';

/** Profile names from the project's settings. */
export function readProfiles(root: string): string[] {
    return readSettings(root).profiles;
}

const KEY = 'hurl.activeProfile';

/** Status bar picker for the active profile; runs, tests and notebooks use it. */
export class ProfilePicker implements vscode.Disposable {
    private readonly item = vscode.window.createStatusBarItem('hurl.profile', vscode.StatusBarAlignment.Left, 50);
    private readonly subs: vscode.Disposable[] = [];
    private readonly changed = new vscode.EventEmitter<string>();
    /** Fires with the project root whose active profile changed. */
    readonly onDidChange = this.changed.event;

    constructor(private readonly state: vscode.Memento) {
        this.item.name = 'Hurl Profile';
        this.item.command = 'hurl.selectProfile';
        this.subs.push(
            vscode.window.onDidChangeActiveTextEditor(() => this.update()),
            vscode.commands.registerCommand('hurl.selectProfile', (root?: unknown) => this.pick(typeof root === 'string' ? root : undefined))
        );
        this.update();
    }

    /** The active profile of the current editor's project. */
    get active(): string | undefined {
        const root = this.root();
        return root ? this.forRoot(root) : undefined;
    }

    /** Each project (each folder with a .hurl/ directory) keeps its own profile. */
    forRoot(root: string): string | undefined {
        return this.state.get<string>(`${KEY}:${root}`) || undefined;
    }

    forFile(file: string): string | undefined {
        return this.forRoot(projectRoot(file));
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
        // Only beside Hurl files, so it stays out of the way in other projects' code.
        if (!relevant) {
            this.item.hide();
            return;
        }
        this.item.text = `$(server-environment) Hurl: ${this.active ?? 'default'}`;
        this.item.tooltip = 'Hurl profile (from .hurl/settings.json) used for this project\'s runs, tests and notebooks. Not a VS Code profile. Click to change.';
        this.item.show();
    }

    /** Makes `name` (or no profile) the active one for the project at `root`. */
    async setForRoot(root: string, name: string | undefined): Promise<void> {
        await this.state.update(`${KEY}:${root}`, name);
        this.update();
        this.changed.fire(root);
    }

    async pick(forRoot?: string): Promise<void> {
        const root = forRoot ?? this.root();
        const names = root ? readProfiles(root) : [];
        const items: (vscode.QuickPickItem & { value?: string })[] = [
            { label: '$(circle-slash) default', value: undefined, description: 'Shared variables only, no profile' },
            ...names.map((n) => ({ label: n, value: n, description: n === this.active ? 'active' : undefined }))
        ];
        if (names.length === 0) {
            items.push({ label: '$(add) Add profiles in .hurl/settings.json', value: '__open__' });
        }
        const choice = await vscode.window.showQuickPick(items, { title: 'Hurl profile', placeHolder: (root ? this.forRoot(root) : undefined) ?? 'default' });
        if (!choice) {
            return;
        }
        if (choice.value === '__open__') {
            if (root) {
                const file = vscode.Uri.file(path.join(root, '.hurl', 'settings.json'));
                await vscode.window.showTextDocument(file).then(undefined, () => vscode.window.showInformationMessage('Run "Hurl: New Project" to create .hurl/settings.json.'));
            }
            return;
        }
        if (!root) {
            return;
        }
        await this.setForRoot(root, choice.value);
    }

    dispose(): void {
        this.changed.dispose();
        this.item.dispose();
        this.subs.forEach((s) => s.dispose());
    }
}
