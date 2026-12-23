import { execFile } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { Cookie, cookieFacts, cookieNote, cookiePartError, deleteArgs, domainOf, setArgs, sortCookies } from './cookiesModel';
import { parseJson } from './json';
import { ProfilePicker } from './profiles';
import { cookieJarFile } from './project';
import { byTarget, revealLine } from './response';
import { ToolCommand } from './server';
import { findProjects, projectItem, targetProject } from './sidebar';
import { ensureTrusted } from './trust';

export type CookieNode =
    | { type: 'project'; root: string }
    | { type: 'domain'; root: string; domain: string; cookies: Cookie[] }
    | { type: 'cookie'; root: string; cookie: Cookie };

/** Hurl's Cookies view: the cookies kept between runs with the project's profile, and what set each. */
export class CookiesView implements vscode.TreeDataProvider<CookieNode>, vscode.Disposable {
    private readonly changed = new vscode.EventEmitter<void>();
    readonly onDidChangeTreeData = this.changed.event;
    private readonly subs: vscode.Disposable[];
    private timer: NodeJS.Timeout | undefined;
    /** Set once the view exists: its title names the profile. */
    view: vscode.TreeView<CookieNode> | undefined;

    constructor(private readonly tool: () => ToolCommand, private readonly profiles: ProfilePicker) {
        const watcher = vscode.workspace.createFileSystemWatcher('**/.hurl/cache/cookies.*');
        const soon = () => this.soon();
        this.subs = [
            watcher, watcher.onDidCreate(soon), watcher.onDidDelete(soon), watcher.onDidChange(soon),
            profiles.onDidChange(() => this.refresh()),
            vscode.workspace.onDidGrantWorkspaceTrust(soon)
        ];
    }

    refresh(): void {
        this.changed.fire();
    }

    /** Refreshes in a moment: a run writes the jar and its origins one after the other. */
    soon(): void {
        clearTimeout(this.timer);
        this.timer = setTimeout(() => this.refresh(), 150);
    }

    /** `hurl-tools cookies <args>` for `root`: the cookies in its jar after it ran. */
    private exec(root: string, args: string[], stdin = ''): Promise<Cookie[]> {
        const t = this.tool();
        const profile = this.profiles.forRoot(root);
        const legacy = t.source === 'legacy-setting';
        const all = [...(legacy ? [] : t.args.slice(0, -1)), 'cookies', '--json', '--root', root, ...(profile ? ['--profile', profile] : []), ...args];
        return new Promise((resolve, reject) => {
            const child = execFile(legacy ? 'hurl-tools' : t.command, all, { cwd: root, maxBuffer: 64 * 1024 * 1024, windowsHide: true }, (err, stdout, stderr) => {
                if (err) {
                    reject(new Error(String(stderr || err.message).replace(/^error:\s*/i, '').trim().split('\n')[0]));
                    return;
                }
                try {
                    resolve(sortCookies((parseJson(stdout) as { cookies: Cookie[] }).cookies));
                } catch (e) {
                    reject(e as Error);
                }
            });
            // The tool may exit without reading it.
            child.stdin?.on('error', () => undefined);
            child.stdin?.end(stdin);
        });
    }

    /** The cookies of `root`; none without a jar, or in Restricted Mode, which runs no tool. */
    async list(root: string): Promise<Cookie[]> {
        return vscode.workspace.isTrusted && fs.existsSync(path.join(root, '.hurl', 'cache', cookieJarFile(this.profiles.forRoot(root)))) ? this.exec(root, ['list']) : [];
    }

    private async domains(root: string): Promise<CookieNode[]> {
        const byDomain = new Map<string, Cookie[]>();
        for (const c of await this.list(root)) {
            const domain = domainOf(c).toLowerCase();
            byDomain.set(domain, [...(byDomain.get(domain) ?? []), c]);
        }
        return [...byDomain].map(([domain, cookies]) => ({ type: 'domain', root, domain, cookies }));
    }

    async getChildren(node?: CookieNode): Promise<CookieNode[]> {
        if (!node) {
            const roots = await findProjects();
            const profile = roots.length === 1 ? this.profiles.forRoot(roots[0]) : undefined;
            if (this.view) {
                this.view.description = profile && `profile ${profile}`;
            }
            if (roots.length === 1) {
                return this.domains(roots[0]);
            }
            // Only projects that have cookies: with none at all, the view says how they get here.
            const filled = await Promise.all(roots.map(async (root) => (await this.list(root)).length > 0));
            return roots.filter((_, i) => filled[i]).map((root) => ({ type: 'project', root }));
        }
        if (node.type === 'project') {
            return this.domains(node.root);
        }
        return node.type === 'domain' ? node.cookies.map((cookie) => ({ type: 'cookie', root: node.root, cookie })) : [];
    }

    getTreeItem(node: CookieNode): vscode.TreeItem {
        if (node.type === 'project') {
            const item = projectItem(node.root);
            const profile = this.profiles.forRoot(node.root);
            if (profile) {
                item.description = `${item.description}, profile ${profile}`;
            }
            return item;
        }
        if (node.type === 'domain') {
            const item = new vscode.TreeItem(node.domain, vscode.TreeItemCollapsibleState.Expanded);
            item.id = `${node.root}\n${node.domain}`;
            item.iconPath = new vscode.ThemeIcon('globe');
            item.contextValue = 'hurlCookieDomain';
            return item;
        }
        const c = node.cookie;
        const item = new vscode.TreeItem(c.name);
        item.id = [node.root, c.domain, c.path, c.name].join('\n');
        item.description = cookieNote(c);
        item.iconPath = new vscode.ThemeIcon(c.expired ? 'circle-slash' : 'tag');
        const tip = new vscode.MarkdownString();
        // A server wrote these: as code, never as Markdown.
        tip.appendCodeblock(cookieFacts(c).map(([k, v]) => `${k}: ${v.length > 500 ? `${v.slice(0, 500)}…` : v}`).join('\n'), 'text');
        item.tooltip = tip;
        const target = this.source(node);
        item.contextValue = target ? 'hurlCookie.source' : 'hurlCookie';
        item.command = target
            ? { command: 'hurl.cookies.openSource', title: 'Open What Set It', arguments: [node] }
            : { command: 'hurl.cookies.edit', title: 'Edit Cookie', arguments: [node] };
        return item;
    }

    private source(node: CookieNode & { type: 'cookie' }): { file: string; line: number } | undefined {
        const by = node.cookie.by;
        const target = by && (by.script || by.from) ? byTarget(node.root, '', by) : undefined;
        return target && fs.existsSync(target.file) ? target : undefined;
    }

    /** The cookie a command acts on: its node, or one picked from a list. */
    private async pick(node: CookieNode | undefined, title: string, fits: (n: CookieNode & { type: 'cookie' }) => boolean = () => true): Promise<(CookieNode & { type: 'cookie' }) | undefined> {
        if (node?.type === 'cookie') {
            return node;
        }
        const root = node?.root ?? await targetProject('Cookies of which project?');
        if (!root || !(await ensureTrusted())) {
            return undefined;
        }
        const nodes = (await this.list(root)).map((cookie) => ({ type: 'cookie' as const, root, cookie })).filter(fits);
        if (!nodes.length) {
            void vscode.window.showInformationMessage('No cookies there. The ones a server or script sets are kept between runs and show in the Cookies view.');
            return undefined;
        }
        const pick = await vscode.window.showQuickPick(
            nodes.map((n) => ({ label: n.cookie.name, description: domainOf(n.cookie), detail: cookieNote(n.cookie) || undefined, node: n })),
            { title, matchOnDescription: true, matchOnDetail: true }
        );
        return pick?.node;
    }

    /** Runs a change and shows why it failed, if it did. */
    private async change(root: string, args: string[], stdin?: string): Promise<boolean> {
        if (!(await ensureTrusted())) {
            return false;
        }
        try {
            await this.exec(root, args, stdin);
            return true;
        } catch (e) {
            void vscode.window.showErrorMessage(`Couldn't change the cookies: ${(e as Error).message}`);
            return false;
        } finally {
            this.refresh();
        }
    }

    async show(): Promise<void> {
        await vscode.commands.executeCommand('hurl.cookies.focus');
    }

    async add(node?: CookieNode): Promise<void> {
        const root = node?.root ?? await targetProject('Add a cookie to which project?');
        if (!root) {
            void vscode.window.showInformationMessage('Create a Hurl project first.');
            return;
        }
        const ask = (part: 'domain' | 'name' | 'value', title: string, prompt: string) =>
            vscode.window.showInputBox({ title, prompt, ignoreFocusOut: true, validateInput: (v) => cookiePartError(part, part === 'value' ? v : v.trim()) });
        const domain = node?.type === 'domain' ? node.domain : (await ask('domain', 'Add Cookie: domain', 'The host it is sent to, such as api.example.com'))?.trim();
        if (!domain) {
            return;
        }
        const name = (await ask('name', `Add Cookie for ${domain}: name`, 'Such as session'))?.trim();
        if (!name) {
            return;
        }
        const value = await ask('value', `Add Cookie ${name}: value`, `Requests to ${domain} send it from the next run on`);
        if (value !== undefined) {
            await this.change(root, setArgs({ domain, name, path: '/' }), value);
        }
    }

    async edit(node?: CookieNode): Promise<void> {
        const n = await this.pick(node, 'Edit Cookie');
        if (!n) {
            return;
        }
        const c = n.cookie;
        const value = await vscode.window.showInputBox({
            title: `Edit Cookie ${c.name}`,
            prompt: `Requests to ${domainOf(c)} send it from the next run on`,
            value: c.value,
            ignoreFocusOut: true,
            validateInput: (v) => cookiePartError('value', v)
        });
        if (value !== undefined && value !== c.value) {
            await this.change(n.root, setArgs(c), value);
        }
    }

    async copy(node?: CookieNode): Promise<void> {
        const n = await this.pick(node, 'Copy Cookie Value');
        if (n) {
            await vscode.env.clipboard.writeText(n.cookie.value);
            vscode.window.setStatusBarMessage(`Copied the value of ${n.cookie.name}`, 2000);
        }
    }

    async remove(node?: CookieNode): Promise<void> {
        const n = await this.pick(node, 'Delete Cookie');
        if (n) {
            await this.change(n.root, deleteArgs(n.cookie));
        }
    }

    /** Deletes every cookie of a domain, or of the project. */
    async clear(node?: CookieNode): Promise<void> {
        const root = node?.root ?? await targetProject('Clear the cookies of which project?');
        if (!root) {
            return;
        }
        const domain = node?.type === 'domain' ? node.domain : undefined;
        const profile = this.profiles.forRoot(root);
        const what = `every cookie of ${domain ?? path.basename(root)}${profile ? ` with profile ${profile}` : ''}`;
        const ok = await vscode.window.showWarningMessage(`Delete ${what}?`, { modal: true, detail: 'The next run starts without them, so signed-in sessions end.' }, 'Delete');
        if (ok === 'Delete') {
            await this.change(root, ['clear', ...(domain ? ['--domain', domain] : [])]);
        }
    }

    async openSource(node?: CookieNode): Promise<void> {
        const n = await this.pick(node, 'Open What Set the Cookie', (c) => !!this.source(c));
        const target = n && this.source(n);
        if (target) {
            await revealLine(target.file, target.line);
        } else if (n) {
            void vscode.window.showInformationMessage(`Nothing noted what set ${n.cookie.name}, or that file is gone.`);
        }
    }

    dispose(): void {
        clearTimeout(this.timer);
        this.subs.forEach((s) => s.dispose());
        this.changed.dispose();
    }
}
