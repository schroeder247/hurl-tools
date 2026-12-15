import * as path from 'path';
import * as vscode from 'vscode';
import { findHurlFiles } from './discovery';
import { HurlEntry, parseEntries } from './model';
import { HurlEntryResult, projectRoot, ResultStore } from './run';


type RequestNode =
    | { kind: 'project'; root: string; files: string[] }
    | { kind: 'folder'; root: string; dir: string; files: string[] }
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
            this.files = (await findHurlFiles()).map((u) => u.fsPath).sort();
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
                return level(root, root, files);
            }
            return [...byRoot].sort(([a], [b]) => a.localeCompare(b)).map(([root, files]) => ({ kind: 'project', root, files }));
        }
        if (node.kind === 'project') {
            return level(node.root, node.root, node.files);
        }
        if (node.kind === 'folder') {
            return level(node.root, node.dir, node.files);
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
        if (node.kind === 'folder') {
            const item = new vscode.TreeItem(vscode.Uri.file(node.dir), vscode.TreeItemCollapsibleState.Expanded);
            item.iconPath = vscode.ThemeIcon.Folder;
            item.contextValue = 'hurlFolder';
            return item;
        }
        if (node.kind === 'file') {
            const item = new vscode.TreeItem(vscode.Uri.file(node.file), vscode.TreeItemCollapsibleState.Collapsed);
            // Expandable items with a resourceUri get a folder icon unless told otherwise.
            item.iconPath = vscode.ThemeIcon.File;
            item.contextValue = 'hurlFile';
            const results = this.store.forFile(node.file);
            if (results?.size) {
                const all = [...results.values()];
                const failed = all.filter(failedEntry).length;
                item.description = failed ? `✗ ${failed} failed` : `✓ ${all.length} passed`;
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

/** The folders and files directly in `dir`, from `files` (all under it), folders first. */
function level(root: string, dir: string, files: string[]): RequestNode[] {
    const folders = new Map<string, string[]>();
    const here: RequestNode[] = [];
    for (const file of files) {
        const rel = path.relative(dir, file);
        const first = rel.split(path.sep)[0];
        if (first === rel) {
            here.push({ kind: 'file', file, root });
        } else {
            const sub = path.join(dir, first);
            folders.set(sub, [...(folders.get(sub) ?? []), file]);
        }
    }
    const subfolders: RequestNode[] = [...folders].sort(([a], [b]) => a.localeCompare(b)).map(([d, fs]) => ({ kind: 'folder', root, dir: d, files: fs }));
    return [...subfolders, ...here];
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
    if (n?.kind === 'folder') {
        return vscode.Uri.file(n.dir);
    }
    return undefined;
}

function failedEntry(e: HurlEntryResult): boolean {
    return e.calls.length === 0 || e.asserts.some((a) => !a.success);
}
