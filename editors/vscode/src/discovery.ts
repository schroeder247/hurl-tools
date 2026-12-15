import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { projectRoot } from './run';

/** Folders never worth scanning for requests. */
const ALWAYS_EXCLUDED = ['**/node_modules/**', '**/.git/**'];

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
        return found;
    }
    const inProjects = found.filter((u) => inHurlProject(u.fsPath));
    if (projectOnly === 'always' || inProjects.length > 0) {
        return inProjects;
    }
    return found;
}
