import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { environmentSecrets, inheritedLevels, isValidSecretName, missingSecrets, readSettings, secretEnv } from './project';
import { requireSecret } from './projectEdit';
import { projectRoot } from './run';
import { editText } from './sidebar';

/**
 * Per-project secrets kept in VS Code's SecretStorage (the OS keychain), never in the repo.
 * They reach Hurl as `HURL_SECRET_<name>`, so Hurl treats them as secrets and redacts them.
 * A project lists the names it needs under `variables.requiredSecrets` in `.hurl/settings.json`.
 */
export class ProjectSecrets implements vscode.Disposable {
    private readonly emitter = new vscode.EventEmitter<string>();
    readonly onDidChange = this.emitter.event;
    private readonly prompted = new Set<string>();
    private readonly subs: vscode.Disposable[] = [];

    constructor(private readonly storage: vscode.SecretStorage) {
        this.subs.push(
            vscode.commands.registerCommand('hurl.setSecret', (uri?: vscode.Uri, name?: string) => this.set(this.rootFor(uri), name)),
            vscode.commands.registerCommand('hurl.removeSecret', (uri?: vscode.Uri) => this.remove(this.rootFor(uri))),
            vscode.window.onDidChangeActiveTextEditor((e) => this.offerFor(e)),
            vscode.workspace.onDidGrantWorkspaceTrust(() => this.offerFor(vscode.window.activeTextEditor))
        );
    }

    /** Asks for the missing secrets of the project an editor shows, once its folder is trusted. */
    private offerFor(e: vscode.TextEditor | undefined): void {
        if (vscode.workspace.isTrusted && e?.document.languageId === 'hurl' && e.document.uri.scheme === 'file') {
            void this.promptIfMissing(projectRoot(e.document.uri.fsPath));
        }
    }

    private key(root: string): string {
        return `hurl.secrets:${root}`;
    }

    private rootFor(uri?: vscode.Uri): string | undefined {
        const file = uri ?? vscode.window.activeTextEditor?.document.uri;
        if (file?.scheme === 'file') {
            return projectRoot(file.fsPath);
        }
        return vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    }

    /** The secrets stored for the level at `root` itself. */
    async own(root: string): Promise<Record<string, string>> {
        try {
            return JSON.parse((await this.storage.get(this.key(root))) ?? '{}') as Record<string, string>;
        } catch {
            return {};
        }
    }

    /** The secrets a project sees: those of the workspace levels above it, then its own (nearest wins). */
    async all(root: string): Promise<Record<string, string>> {
        const out: Record<string, string> = {};
        for (const level of [...inheritedLevels(root), root]) {
            Object.assign(out, await this.own(level));
        }
        return out;
    }

    /** Environment variables carrying the project's secrets. */
    async env(root: string): Promise<Record<string, string>> {
        return secretEnv(await this.all(root));
    }

    private async save(root: string, values: Record<string, string>): Promise<void> {
        await this.storage.store(this.key(root), JSON.stringify(values));
        this.emitter.fire(root);
    }

    async store(root: string, name: string, value: string): Promise<void> {
        if (!isValidSecretName(name)) {
            throw new Error(`Invalid secret name: ${name}`);
        }
        await this.save(root, { ...(await this.own(root)), [name]: value });
    }

    async set(root: string | undefined, name?: string): Promise<void> {
        if (!root) {
            void vscode.window.showWarningMessage('Open a folder or a .hurl file first.');
            return;
        }
        const stored = await this.all(root);
        if (!name) {
            const required = readSettings(root).requiredSecrets;
            const items: vscode.QuickPickItem[] = [
                ...required.map((n) => ({ label: n, description: n in stored ? 'set' : 'required, not set' })),
                ...Object.keys(stored).filter((n) => !required.includes(n)).map((n) => ({ label: n, description: 'set' })),
                { label: '$(add) New secret…', alwaysShow: true }
            ];
            const pick = items.length > 1
                ? await vscode.window.showQuickPick(items, { title: `Hurl secrets · ${path.basename(root)}`, placeHolder: 'Choose a secret to set' })
                : items[0];
            if (!pick) {
                return;
            }
            name = pick.label.startsWith('$(add)')
                ? await vscode.window.showInputBox({
                    title: 'New Hurl secret',
                    prompt: 'Variable name, used as {{name}} in .hurl files',
                    validateInput: (v) => (isValidSecretName(v) ? undefined : 'Use letters, digits, - and _, not starting with a digit')
                })
                : pick.label;
            if (!name) {
                return;
            }
        }
        const value = await vscode.window.showInputBox({
            title: `Set secret ${name}`,
            prompt: 'Stored in your OS keychain for this project only. Hurl redacts it in all output.',
            password: true,
            ignoreFocusOut: true
        });
        if (value === undefined) {
            return;
        }
        await this.store(root, name, value);
        // Teammates get asked for it too, and the editor knows {{name}} is defined: record
        // the name (never the value) in the project's settings.json.
        if (fs.existsSync(path.join(root, '.hurl')) && !readSettings(root).requiredSecrets.includes(name)) {
            const settings = path.join(root, '.hurl', 'settings.json');
            await editText(settings, (text) => requireSecret(text, name));
        }
        vscode.window.setStatusBarMessage(`Hurl secret ${name} saved`, 3000);
    }

    /** Removes one stored secret of the project at `root`. */
    async removeName(root: string, name: string): Promise<void> {
        const stored = await this.own(root);
        delete stored[name];
        await this.save(root, stored);
    }

    async remove(root: string | undefined): Promise<void> {
        if (!root) {
            return;
        }
        const stored = await this.own(root);
        const names = Object.keys(stored);
        if (names.length === 0) {
            void vscode.window.showInformationMessage('This project has no stored secrets.');
            return;
        }
        const pick = await vscode.window.showQuickPick(names, { title: 'Remove Hurl secret', canPickMany: true });
        if (!pick?.length) {
            return;
        }
        pick.forEach((n) => delete stored[n]);
        await this.save(root, stored);
    }

    /** Once per session and project, offers to set required secrets that have no value. */
    async promptIfMissing(root: string): Promise<void> {
        if (this.prompted.has(root)) {
            return;
        }
        this.prompted.add(root);
        const missing = missingSecrets(readSettings(root).requiredSecrets, { ...environmentSecrets(), ...(await this.all(root)) });
        if (missing.length === 0) {
            return;
        }
        const choice = await vscode.window.showInformationMessage(
            `This Hurl project needs ${missing.length === 1 ? 'a secret' : 'secrets'} you have not set: ${missing.join(', ')}.`,
            'Set Secrets'
        );
        if (choice) {
            for (const name of missing) {
                await this.set(root, name);
            }
        }
    }

    dispose(): void {
        this.emitter.dispose();
        this.subs.forEach((s) => s.dispose());
    }
}
