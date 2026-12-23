import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { projectRoot } from './run';

/** Folders never worth scanning for requests; .hurl/cache holds the scratch file. */
const ALWAYS_EXCLUDED = ['**/node_modules/**', '**/.git/**', '**/.hurl/cache/**', '**/.hurl/history/**'];

/** Combines globs into one `{a,b}` pattern. */
function union(globs: string[]): string | undefined {
    const unique = [...new Set(globs.filter(Boolean))];
    if (unique.length === 0) {
        return undefined;
    }
    return unique.length === 1 ? unique[0] : `{${unique.join(',')}}`;
}

/** Globs a setting such as files.exclude turns on (`{ "glob": true }`). */
function enabledGlobs(section: string, key: string): string[] {
    const value = vscode.workspace.getConfiguration(section).get<Record<string, unknown>>(key) ?? {};
    return Object.entries(value).filter(([, on]) => on === true).map(([glob]) => glob);
}

/**
 * A library file holds requests other files run with `hurl.run()`: its name starts with
 * `_` (`_item.hurl`), or a `# @library` comment comes before its first request. It is not
 * a test of its own, so test runs and Test Explorer leave it out.
 */
export function isLibraryFile(file: string, text?: string): boolean {
    if (path.basename(file).startsWith('_')) {
        return true;
    }
    let content = text;
    if (content === undefined) {
        try {
            content = fs.readFileSync(file, 'utf8');
        } catch {
            return false;
        }
    }
    for (const line of content.split(/\r?\n/)) {
        const t = line.trim();
        if (/^#\s*@library\b/.test(t)) {
            return true;
        }
        if (t && !t.startsWith('#')) {
            return false;
        }
    }
    return false;
}

/** True when `file` sits in a Hurl project: a folder with a `.hurl/` directory. */
export function inHurlProject(file: string): boolean {
    return fs.existsSync(path.join(projectRoot(file), '.hurl'));
}

/**
 * The .hurl files that are the workspace's requests and tests. `hurl.testing.include` and
 * `hurl.testing.exclude` choose them, along with files.exclude and search.exclude. Once
 * the workspace has a Hurl project (a `.hurl/` folder), only files in projects count, so
 * .hurl files that are data for the app's own tests (fixtures, examples) stay out.
 */
export async function findHurlFiles(token?: vscode.CancellationToken): Promise<vscode.Uri[]> {
    const cfg = vscode.workspace.getConfiguration('hurl.testing');
    const include = union(cfg.get<string[]>('include', ['**/*.hurl'])) ?? '**/*.hurl';
    const exclude = union([
        ...ALWAYS_EXCLUDED,
        ...cfg.get<string[]>('exclude', []),
        ...enabledGlobs('files', 'exclude'),
        ...enabledGlobs('search', 'exclude')
    ]);
    const found = (await vscode.workspace.findFiles(include, exclude ?? null, 5000, token))
        .filter((u) => u.fsPath.endsWith('.hurl') && !path.basename(u.fsPath).startsWith('.'));
    const projectOnly = cfg.get<'auto' | 'always' | 'never'>('onlyInProjects', 'auto');
    if (projectOnly === 'never') {
        return remember(found);
    }
    const inProjects = found.filter((u) => inHurlProject(u.fsPath));
    if (projectOnly === 'always' || inProjects.length > 0) {
        return remember(inProjects);
    }
    return remember(found);
}

/** The files the last search found, to know what a deleted folder held. */
let lastFound: string[] = [];

function remember(found: vscode.Uri[]): vscode.Uri[] {
    lastFound = found.map((u) => u.fsPath);
    return found;
}

const folderListeners = new Set<() => void>();
let folderWatcher: vscode.Disposable | undefined;

/**
 * Calls `listener` when a folder with requests or a `.hurl/` appears or goes away.
 *
 * VS Code reports a folder that is copied, checked out, renamed or deleted as one event for
 * the folder, often with none for its files (on Linux, nearly always), so a watcher for
 * `*.hurl` never hears of them. Anything that lists files needs this next to its watcher.
 */
export function onFoldersChange(listener: () => void): vscode.Disposable {
    // A wrapper of its own, so the same function can be registered twice.
    const call = () => listener();
    folderListeners.add(call);
    folderWatcher ??= watchFolders(() => folderListeners.forEach((l) => l()));
    return new vscode.Disposable(() => {
        folderListeners.delete(call);
        if (folderListeners.size === 0) {
            folderWatcher?.dispose();
            folderWatcher = undefined;
        }
    });
}

function watchFolders(changed: () => void): vscode.Disposable {
    const watcher = vscode.workspace.createFileSystemWatcher('**', false, true, false);
    return vscode.Disposable.from(
        watcher,
        watcher.onDidCreate(async (uri) => {
            if (await isFolderWithHurl(uri)) {
                changed();
            }
        }),
        watcher.onDidDelete((uri) => {
            const inside = uri.fsPath + path.sep;
            if (path.basename(uri.fsPath) === '.hurl' || lastFound.some((f) => f.startsWith(inside))) {
                changed();
            }
        })
    );
}

async function isFolderWithHurl(uri: vscode.Uri): Promise<boolean> {
    const parts = uri.fsPath.split(path.sep);
    const project = parts.lastIndexOf('.hurl');
    if (parts.includes('node_modules') || parts.includes('.git') || (project >= 0 && ['cache', 'history'].includes(parts[project + 1]))) {
        return false;
    }
    try {
        if (!((await vscode.workspace.fs.stat(uri)).type & vscode.FileType.Directory)) {
            return false;
        }
    } catch {
        return false; // Gone again.
    }
    if (project >= 0) {
        return true;
    }
    const pattern = new vscode.RelativePattern(uri, '**/{*.hurl,.hurl/**}');
    return (await vscode.workspace.findFiles(pattern, union(ALWAYS_EXCLUDED), 1)).length > 0;
}
