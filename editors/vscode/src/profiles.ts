import * as path from 'path';
import * as vscode from 'vscode';
import { profileDefinitions, profileSummary, readSettings } from './project';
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
    /** The project the item shows the profile of, while it is shown. */
    private shown: string | undefined;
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

    /** The active profile of every project that has one, by project root. */
    all(): Record<string, string> {
        const out: Record<string, string> = {};
        for (const key of this.state.keys()) {
            const name = key.startsWith(`${KEY}:`) ? this.state.get<string>(key) : undefined;
            if (name) {
                out[key.slice(KEY.length + 1)] = name;
            }
        }
        return out;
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
        const notebook = vscode.window.activeNotebookEditor;
        if (!doc && !notebook && this.shown) {
            // A webview has focus (the response viewer beside a .hurl file): keep the item.
            this.item.text = `$(server-environment) Hurl: ${this.forRoot(this.shown) ?? 'default'}`;
            return;
        }
        const relevant = doc?.languageId === 'hurl' || notebook?.notebook.notebookType === 'hurl-notebook';
        // Only beside Hurl files, so it stays out of the way in other projects' code.
        this.shown = relevant ? this.root() : undefined;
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
        const defs = root ? profileDefinitions(root) : {};
        const current = root ? this.forRoot(root) : undefined;
        const items: (vscode.QuickPickItem & { value?: string })[] = [
            { label: '$(circle-slash) default', value: undefined, description: current === undefined ? 'active' : undefined, detail: 'Shared variables only, no profile' },
            ...names.map((n) => ({ label: n, value: n, description: n === current ? 'active' : undefined, detail: profileSummary(defs[n]) || 'Changes nothing yet' }))
        ];
        if (root) {
            items.push({ label: '', kind: vscode.QuickPickItemKind.Separator });
            items.push({ label: '$(add) Add Profile...', value: '__add__', detail: 'An environment such as dev or staging, in .hurl/settings.json' });
            if (names.length) {
                items.push({ label: '$(go-to-file) Edit Profiles in settings.json', value: '__open__' });
            }
            items.push({ label: '$(settings-gear) Project Settings', value: '__settings__', detail: 'Redirects, timeouts, retries and every other setting, also per profile' });
        }
        const choice = await vscode.window.showQuickPick(items, { title: 'Hurl profile', placeHolder: (root ? this.forRoot(root) : undefined) ?? 'default' });
        if (!choice) {
            return;
        }
        if (choice.value === '__add__') {
            await vscode.commands.executeCommand('hurl.profile.add', { root });
            return;
        }
        if (choice.value === '__settings__') {
            await vscode.commands.executeCommand('hurl.openSettings', { root });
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
