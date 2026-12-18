import * as fs from 'fs';
import * as path from 'path';

/** `# @before x.js`, `# @after x.js`, `# @onError x.js` above a request. */
const HOOK = /^\s*#\s*@(?:before|after|onError)\s+(\S+)/gm;
/** `hurl.run("item.hurl"` in a script. */
const RUN = /\bhurl\.run\(\s*["'`]([^"'`]+)["'`]/g;
/** `vars: { id, page: 2 }` right after the target, before the call closes. */
const RUN_VARS = /^[^)]*?\bvars\s*:\s*\{([^}]*)\}/;

/** The variable names a `hurl.run(target, { vars: { a, b: 1 } })` call passes, from the text after the target. */
export function runVars(after: string): string[] {
    const m = RUN_VARS.exec(after.slice(0, 400));
    if (!m) {
        return [];
    }
    return m[1].split(',')
        .map((p) => p.split(':')[0].trim().replace(/^["'`]|["'`]$/g, ''))
        .filter((k) => /^[A-Za-z_][\w.-]*$/.test(k));
}

export interface HelperScan {
    /** The project folder (with `.hurl/`) of a file. */
    rootOf: (file: string) => string;
    /** The workspace levels above a project, outermost first. */
    levelsOf: (root: string) => string[];
    read?: (file: string) => string | undefined;
}

function readOr(file: string): string | undefined {
    try {
        return fs.readFileSync(file, 'utf8');
    } catch {
        return undefined;
    }
}

/** The script a hook comment names, from the project's scripts or a level above. */
function resolveScript(name: string, root: string, levels: string[], read: (f: string) => string | undefined): { file: string; text: string } | undefined {
    const rel = name.replace(/^\.\//, '').replace(/^scripts\//, '');
    for (const level of [root, ...[...levels].reverse()]) {
        const file = path.join(level, '.hurl', 'scripts', rel);
        const text = read(file);
        if (text !== undefined) {
            return { file, text };
        }
    }
    return undefined;
}

/**
 * Helper files: files that a hook runs with `hurl.run("x.hurl", { vars })` and that read
 * one of the variables passed in. They can't run on their own (the caller gives them
 * their inputs), so test runs and Test Explorer leave them out, like `_x.hurl` and
 * `# @library` files. Maps each helper to the scripts that call it.
 */
export function calledHelpers(files: string[], scan: HelperScan): Map<string, string[]> {
    const read = scan.read ?? readOr;
    const known = new Set(files.map((f) => path.resolve(f)));
    const helpers = new Map<string, string[]>();
    const scripts = new Map<string, { file: string; text: string } | undefined>();
    for (const caller of files) {
        const text = read(caller);
        if (!text) {
            continue;
        }
        const root = scan.rootOf(caller);
        for (const hook of text.matchAll(HOOK)) {
            const key = `${root}\0${hook[1]}`;
            if (!scripts.has(key)) {
                scripts.set(key, resolveScript(hook[1], root, scan.levelsOf(root), read));
            }
            const script = scripts.get(key);
            if (!script) {
                continue;
            }
            for (const call of script.text.matchAll(RUN)) {
                const passed = runVars(script.text.slice((call.index ?? 0) + call[0].length));
                if (passed.length === 0) {
                    continue;
                }
                // The runner looks next to the caller first, then in the project.
                const target = [path.resolve(path.dirname(caller), call[1]), path.resolve(root, call[1])]
                    .find((t) => known.has(t));
                if (!target || target === path.resolve(caller)) {
                    continue;
                }
                const body = read(target) ?? '';
                const esc = (v: string) => v.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
                if (passed.some((v) => new RegExp(`\\{\\{\\s*${esc(v)}\\s*\\}\\}`).test(body))) {
                    const by = helpers.get(target) ?? [];
                    const name = path.basename(script.file);
                    if (!by.includes(name)) {
                        by.push(name);
                    }
                    helpers.set(target, by);
                }
            }
        }
    }
    return helpers;
}
