import * as path from 'path';
import * as vscode from 'vscode';
import { HurlEntry, parseEntries } from './model';
import { HurlEntryResult, projectRoot, ResultStore } from './run';

const EXCLUDE = '**/{node_modules,.git,target,out,dist}/**';

type RequestNode =
    | { kind: 'project'; root: string; files: string[] }
    | { kind: 'file'; file: string; root: string }
    | { kind: 'request'; file: string; entry: HurlEntry };

/**
 * The Requests view: every .hurl file in the workspace, grouped by the project (`.hurl/`
 * folder) that owns it, with its requests and their last result.
 */
export class RequestsView implements vscode.TreeDataProvider<RequestNode>, vscode.Disposable {
    private readonly changed = new vscode.EventEmitter<RequestNode | undefined>();
    readonly onDidChangeTreeData = this.changed.event;
    private readonly disposables: vscode.Disposable[] = [];
    private files: string[] | undefined;
    private timer: NodeJS.Timeout | undefined;

    constructor(private readonly store: ResultStore) {
        const watcher = vscode.workspace.createFileSystemWatcher('**/*.hurl');
        this.disposables.push(
            watcher,
            watcher.onDidCreate(() => this.refresh(true)),
            watcher.onDidDelete(() => this.refresh(true)),
            watcher.onDidChange(() => this.refresh()),
            vscode.workspace.onDidChangeWorkspaceFolders(() => this.refresh(true)),
            vscode.workspace.onDidChangeTextDocument((e) => {
                if (e.document.languageId === 'hurl') {
                    this.refresh();
                }
            }),
            store.onDidChange(() => this.refresh())
        );
    }

    /** Re-reads the tree soon; `rescan` also looks for added or removed files. */
    refresh(rescan = false): void {
        if (rescan) {
            this.files = undefined;
        }
        clearTimeout(this.timer);
        this.timer = setTimeout(() => this.changed.fire(undefined), 150);
    }

    private async allFiles(): Promise<string[]> {
        if (!this.files) {
            const found = await vscode.workspace.findFiles('**/*.hurl', EXCLUDE, 2000);
            this.files = found.map((u) => u.fsPath).filter((f) => !path.basename(f).startsWith('.')).sort();
        }
        return this.files;
    }

    async getChildren(node?: RequestNode): Promise<RequestNode[]> {
        if (!node) {
            const byRoot = new Map<string, string[]>();
            for (const f of await this.allFiles()) {
                const root = projectRoot(f);
                byRoot.set(root, [...(byRoot.get(root) ?? []), f]);
            }
            if (byRoot.size === 1) {
                const [[root, files]] = [...byRoot];
                return files.map((file) => ({ kind: 'file', file, root }));
            }
            return [...byRoot].sort(([a], [b]) => a.localeCompare(b)).map(([root, files]) => ({ kind: 'project', root, files }));
        }
        if (node.kind === 'project') {
            return node.files.map((file) => ({ kind: 'file', file, root: node.root }));
        }
        if (node.kind === 'file') {
            const doc = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === node.file);
            const text = doc ? doc.getText() : Buffer.from(await vscode.workspace.fs.readFile(vscode.Uri.file(node.file))).toString('utf8');
            return parseEntries(text).map((entry) => ({ kind: 'request', file: node.file, entry }));
        }
        return [];
    }

    getTreeItem(node: RequestNode): vscode.TreeItem {
        if (node.kind === 'project') {
            const item = new vscode.TreeItem(path.basename(node.root), vscode.TreeItemCollapsibleState.Expanded);
            item.description = vscode.workspace.asRelativePath(node.root, true);
            item.iconPath = new vscode.ThemeIcon('folder-library');
            item.tooltip = `Hurl project at ${node.root}`;
            item.contextValue = 'hurlProject';
            item.resourceUri = vscode.Uri.file(node.root);
            return item;
        }
        if (node.kind === 'file') {
            const item = new vscode.TreeItem(vscode.Uri.file(node.file), vscode.TreeItemCollapsibleState.Collapsed);
            const dir = path.relative(node.root, path.dirname(node.file));
            item.description = dir && dir !== '.' ? dir : undefined;
            item.contextValue = 'hurlFile';
            const results = this.store.forFile(node.file);
            if (results?.size) {
                const failed = [...results.values()].filter(failedEntry).length;
                item.iconPath = new vscode.ThemeIcon(failed ? 'error' : 'pass', new vscode.ThemeColor(failed ? 'testing.iconFailed' : 'testing.iconPassed'));
            }
            item.command = { command: 'vscode.open', title: 'Open', arguments: [vscode.Uri.file(node.file)] };
            return item;
        }
        const e = node.entry;
        const result = this.store.get(node.file, e.line + 1);
        const item = new vscode.TreeItem(`${e.method} ${e.url}`, vscode.TreeItemCollapsibleState.None);
        item.contextValue = result ? 'hurlRequestWithResult' : 'hurlRequest';
        item.tooltip = new vscode.MarkdownString(`**${e.method}** \`${e.url}\`\n\n${path.basename(node.file)}, line ${e.line + 1}`);
        if (result) {
            const status = result.calls.at(-1)?.response.status;
            item.description = `${status ?? 'error'} · ${result.time} ms`;
            item.iconPath = new vscode.ThemeIcon(failedEntry(result) ? 'error' : 'pass', new vscode.ThemeColor(failedEntry(result) ? 'testing.iconFailed' : 'testing.iconPassed'));
        } else {
            item.iconPath = new vscode.ThemeIcon('circle-outline');
        }
        const pos = new vscode.Position(e.line, 0);
        item.command = { command: 'vscode.open', title: 'Go to Request', arguments: [vscode.Uri.file(node.file), { selection: new vscode.Range(pos, pos) }] };
        return item;
    }

    dispose(): void {
        clearTimeout(this.timer);
        this.disposables.forEach((d) => d.dispose());
        this.changed.dispose();
    }
}

/** Arguments that Requests view items pass to commands such as hurl.sendRequest. */
export function requestArgs(node: unknown): [vscode.Uri, number] | undefined {
    const n = node as RequestNode | undefined;
    return n?.kind === 'request' ? [vscode.Uri.file(n.file), n.entry.line + 1] : undefined;
}

/** The file of a Requests view item, for file-level commands. */
export function nodeFile(node: unknown): vscode.Uri | undefined {
    const n = node as RequestNode | undefined;
    if (n?.kind === 'file' || n?.kind === 'request') {
        return vscode.Uri.file(n.file);
    }
    if (n?.kind === 'project') {
        return vscode.Uri.file(n.root);
    }
    return undefined;
}

function failedEntry(e: HurlEntryResult): boolean {
    return e.calls.length === 0 || e.asserts.some((a) => !a.success);
}
