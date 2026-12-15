/**
 * The pipeline's model beyond one file: which workspace level and profile each input comes
 * from, and which files the hooks call with `hurl.run`. Reads the disk but not `vscode`,
 * so it is unit-tested with plain mocha.
 */
import * as fs from 'fs';
import * as path from 'path';
import { buildDataFlow, CalledFile, DataFlow, FlowLevel, FlowResult, VariableSource } from './dataFlow';
import { entryLabel, parseEntries } from './model';
import { inheritedLevels } from './project';

/** The project and the workspace levels above it, outermost first. */
export function flowLevels(root: string): FlowLevel[] {
    return [
        ...inheritedLevels(root).map((dir) => ({ dir, label: path.basename(dir) || dir, kind: 'workspace' as const })),
        { dir: root, label: path.basename(root) || root, kind: 'project' }
    ];
}

interface Settings {
    variables?: { inline?: Record<string, unknown> };
    profiles?: Record<string, { variables?: Record<string, unknown> }>;
    requiredSecrets?: string[];
}

function read(file: string): string | undefined {
    try {
        return fs.readFileSync(file, 'utf8');
    } catch {
        return undefined;
    }
}

function lineOf(text: string, key: string): number | undefined {
    const i = text.search(new RegExp(`"${key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}"\\s*:`));
    return i < 0 ? undefined : text.slice(0, i).split('\n').length - 1;
}

/**
 * Where each variable of a project is defined, across its workspace levels, in the order
 * the runner applies them (first wins): secrets; settings (the active profile, then inline
 * values; nearest level first); `.env` files (`.env.<profile>`, `.env.local`, `.env`;
 * nearest level first); the project's capture cache; other profiles; `HURL_` variables.
 */
export function variableSources(root: string, profile?: string, env: NodeJS.ProcessEnv = process.env): (name: string) => VariableSource | undefined {
    const levels = flowLevels(root);
    const nearestFirst = levels.map((l, k) => ({ ...l, k })).reverse();
    const found = new Map<string, VariableSource>();
    const definedAt = new Map<string, Set<number>>();
    const add = (name: string, where: VariableSource) => {
        if (where.level !== undefined) {
            definedAt.set(name, (definedAt.get(name) ?? new Set()).add(where.level));
        }
        if (!found.has(name)) {
            found.set(name, where);
        }
    };
    const settings = nearestFirst.map((l) => {
        const file = path.join(l.dir, '.hurl', 'settings.json');
        const text = read(file) ?? '';
        let json: Settings = {};
        try {
            json = JSON.parse(text.replace(/^\s*\/\/.*$/gm, '')) as Settings;
        } catch {
            // Invalid or missing settings: .env layers only.
        }
        return { ...l, file, text, json };
    });
    const dotenv = (dir: string, level: number, name: string) => {
        const f = path.join(dir, '.hurl', name);
        (read(f) ?? '').split(/\r?\n/).forEach((l, i) => {
            const m = /^\s*(?:export\s+)?([A-Za-z_][\w.-]*)\s*=/.exec(l);
            if (m) {
                add(m[1], { source: name, file: f, line: i, level });
            }
        });
    };
    for (const s of settings) {
        for (const n of s.json.requiredSecrets ?? []) {
            add(n, { source: 'secret', file: s.file, line: lineOf(s.text, n), level: s.k });
        }
    }
    for (const s of settings) {
        if (profile) {
            for (const n of Object.keys(s.json.profiles?.[profile]?.variables ?? {})) {
                add(n, { source: `profile ${profile}`, file: s.file, line: lineOf(s.text, n), level: s.k });
            }
        }
        for (const n of Object.keys(s.json.variables?.inline ?? {})) {
            add(n, { source: 'settings', file: s.file, line: lineOf(s.text, n), level: s.k });
        }
    }
    for (const s of settings) {
        if (profile) {
            dotenv(s.dir, s.k, `.env.${profile}`);
        }
        dotenv(s.dir, s.k, '.env.local');
        dotenv(s.dir, s.k, '.env');
    }
    dotenv(root, levels.length - 1, '.env.cache');
    for (const s of settings) {
        for (const [p, v] of Object.entries(s.json.profiles ?? {})) {
            if (p !== profile) {
                for (const n of Object.keys(v.variables ?? {})) {
                    add(n, { source: `profile ${p}`, file: s.file, line: lineOf(s.text, n), level: s.k });
                }
            }
        }
    }
    for (const k of Object.keys(env)) {
        if (k.startsWith('HURL_SECRET_')) {
            add(k.slice('HURL_SECRET_'.length), { source: 'secret' });
        } else if (k.startsWith('HURL_')) {
            add(k.slice(5), { source: 'HURL_ env' });
        }
    }
    return (name) => {
        const w = found.get(name);
        if (!w) {
            return undefined;
        }
        const others = [...(definedAt.get(name) ?? [])].filter((k) => k !== w.level).sort();
        return others.length ? { ...w, alsoIn: others.map((k) => levels[k].label) } : w;
    };
}

/** Whether `hurl.run` sits in a loop in the script: a `for`, `while`, `.map(` or `.forEach(` before it. */
function inLoop(script: string, name: string): boolean {
    const at = script.search(new RegExp(`hurl\\.run\\(\\s*["'\`]${name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`));
    return at >= 0 && /\b(for|while)\s*\(|\.(map|forEach|flatMap)\(/.test(script.slice(0, at));
}

/** The project folder of a file (nearest folder with `.hurl/`), named when it is not `root`. */
function otherProject(file: string, root: string): string | undefined {
    for (let dir = path.dirname(file); dir !== path.dirname(dir); dir = path.dirname(dir)) {
        if (fs.existsSync(path.join(dir, '.hurl'))) {
            return path.resolve(dir) === path.resolve(root) ? undefined : path.basename(dir);
        }
    }
    return undefined;
}

/** The files this file's hooks run with `hurl.run`, resolved like the runner: the caller's folder, then the project root. */
export function calledFiles(flow: DataFlow, file: string, root: string): CalledFile[] {
    const out = new Map<string, CalledFile>();
    for (const n of flow.nodes) {
        for (const h of n.hooks) {
            for (const name of h.runs) {
                let c = out.get(name);
                if (!c) {
                    const resolved = [path.resolve(path.dirname(file), name), path.resolve(root, name)].find((p) => fs.existsSync(p));
                    const text = resolved ? read(resolved) : undefined;
                    c = {
                        name,
                        file: resolved,
                        project: resolved ? otherProject(resolved, root) : undefined,
                        steps: text ? parseEntries(text).map((e) => ({ index: e.index, label: entryLabel(e), line: e.line, captures: e.captures })) : [],
                        captures: [],
                        callers: []
                    };
                    c.captures = [...new Set(c.steps.flatMap((x) => x.captures))];
                    out.set(name, c);
                }
                const at = scriptPath(file, root, h.script);
                const body = at ? read(at) ?? '' : '';
                const i = body.search(new RegExp(`hurl\\.run\\(\\s*["'\`]${name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`));
                c.callers.push({
                    entry: n.index,
                    phase: h.phase,
                    script: h.script,
                    loop: inLoop(body, name),
                    scriptFile: at,
                    scriptLine: i < 0 ? undefined : body.slice(0, i).split('\n').length - 1,
                    writes: h.writes
                });
            }
        }
    }
    return [...out.values()];
}

/** Where a hook script lives: `.hurl/scripts/`, `.hurl/`, then beside the file. */
export function scriptPath(file: string, root: string, name: string): string | undefined {
    return [path.join(root, '.hurl', 'scripts', name), path.join(root, '.hurl', name), path.resolve(path.dirname(file), name)].find((p) => fs.existsSync(p));
}

export function scriptReader(file: string, root: string): (name: string) => string | undefined {
    return (name) => {
        const p = scriptPath(file, root, name);
        return p ? read(p) : undefined;
    };
}

/** A file's whole pipeline: its data flow, the levels its inputs come from, and the files it calls. */
export function pipelineFlow(
    text: string,
    file: string,
    root: string,
    profile?: string,
    result: (line1: number) => FlowResult | undefined = () => undefined
): DataFlow {
    const script = scriptReader(file, root);
    const flow = buildDataFlow(text, script, variableSources(root, profile), result);
    flow.levels = flowLevels(root);
    flow.called = calledFiles(flow, file, root);
    return flow;
}
