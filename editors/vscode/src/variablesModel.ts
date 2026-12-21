/**
 * What the variable editor shows and how it changes a value where it is stored. The
 * language server says which sources each variable has and which one wins (`hurl/variables`,
 * the same resolution as runs and hovers); this groups them by place, and maps each to an
 * edit of its file. Pure, so it is unit tested without VS Code.
 */
import { findNodeAtLocation, getNodeValue, applyEdits, modify, parse, ParseError, parseTree } from 'jsonc-parser';
import * as path from 'path';
import { dotenvProblem, jsonEditOptions, removeDotenv, renameDotenv, setDotenv, typedValue } from './projectEdit';

/** One place that sets a variable, as `hurl/variables` returns it, highest precedence first. */
export interface VariableSourceInfo {
    source: string;
    kind: 'system' | 'env' | 'cache' | 'file' | 'profile' | 'selected-profile' | 'settings' | 'secret' | 'option' | 'capture';
    file?: string | null;
    line: number;
    value: string;
    secret: boolean;
    /** The level (folder with `.hurl/`) the value belongs to; null when it belongs to none. */
    dir?: string | null;
}

export interface VariablesInfo {
    root: string;
    /** The project, then each level above it. */
    levels: string[];
    variables: { name: string; sources: VariableSourceInfo[] }[];
}

/** Where a value is stored, for reading and writing it. */
export type Place =
    | { kind: 'env'; file: string }
    | { kind: 'json'; file: string; path: string[] }
    | { kind: 'keychain'; root: string };

/** One value of a variable in one place. */
export interface VarCell {
    /** Names the cell in messages from the page; the extension maps it back to a place. */
    id: string;
    name: string;
    value: string;
    /** The file (and profile) it is in, short, e.g. `.env` or `settings.json`. */
    where: string;
    /** The file's path from the outermost level, for the tooltip. */
    whereFull: string;
    /** The value is not sent to the page; `set` says whether there is one. */
    secret?: boolean;
    set?: boolean;
    editable: boolean;
    canDelete: boolean;
    canRename: boolean;
    canOpen: boolean;
}

/** A value that is not the one in use, and why. */
export interface OtherCell extends VarCell {
    relation: 'overridden' | 'profile' | 'unused';
    /** The profile or the file that it depends on. */
    note?: string;
}

export interface VarRow extends VarCell {
    others: OtherCell[];
    /** `.hurl` files that set the variable themselves, for the requests in them. */
    inFiles: string[];
    /** Worth setting in the project itself: the value comes from outside it. */
    canOverride: boolean;
}

export interface VarGroup {
    id: string;
    title: string;
    detail: string;
    icon: string;
    /** Why nothing here can be edited. */
    readOnly?: string;
    collapsed?: boolean;
    rows: VarRow[];
}

export interface AddTarget {
    id: string;
    label: string;
    group: string;
    secret?: boolean;
}

export interface VariablesState {
    root: string;
    projects: { root: string; label: string }[];
    profile?: string;
    profiles: string[];
    groups: VarGroup[];
    targets: AddTarget[];
    /** settings.json files with a syntax error: their values are missing and not editable. */
    broken: string[];
    /** The language server isn't running, so there is nothing to show. */
    offline?: boolean;
    /** The last change, which Undo takes back. */
    lastChange?: string;
}

/** What the extension knows about one secret name. */
export interface SecretInfo {
    name: string;
    /** The level whose keychain entry holds it; undefined when none does. */
    owner?: string;
}

const slash = (p: string) => p.replace(/\\/g, '/');

/** Paths are shown from the folder that holds the outermost level. */
export function shownPath(file: string, levels: string[]): string {
    const base = path.dirname(levels[levels.length - 1] ?? file);
    return slash(path.relative(base, file)) || path.basename(file);
}

/** The profile a source's label names. */
function profileName(source: string): string {
    return source.replace(/^profile: /, '').replace(/ \(not selected\)$/, '');
}

/** Where a source's value can be written; undefined for values no project file holds. */
export function placeOf(src: VariableSourceInfo, name: string): Place | undefined {
    if (!src.file) {
        return undefined;
    }
    switch (src.kind) {
        case 'env':
        case 'cache':
        case 'file':
            return { kind: 'env', file: src.file };
        case 'settings':
            return { kind: 'json', file: src.file, path: ['variables', 'inline', name] };
        case 'secret':
            // `variables.secrets` in settings.json, or a line of the project's secrets file.
            return path.basename(src.file) !== 'settings.json' ? { kind: 'env', file: src.file } : { kind: 'json', file: src.file, path: ['variables', 'secrets', name] };
        case 'profile':
        case 'selected-profile':
            return { kind: 'json', file: src.file, path: ['profiles', profileName(src.source), 'variables', name] };
        default:
            return undefined;
    }
}

export interface BuildInput {
    info: VariablesInfo;
    projects: string[];
    profile?: string;
    profiles: string[];
    secrets: SecretInfo[];
    broken: string[];
    /** Text of a settings.json, to tell a stored secret from a name that is only required. */
    read: (file: string) => string;
    lastChange?: string;
}

/** Overridden values by precedence, then the other profiles' by name: the server gives those in any order. */
function inOrder(others: OtherCell[]): OtherCell[] {
    const profiles = others.filter((o) => o.relation === 'profile').sort((a, b) => (a.note ?? '').localeCompare(b.note ?? ''));
    return [...others.filter((o) => o.relation !== 'profile'), ...profiles];
}

/** The page's state, and the place behind each id in it. */
export function buildVariables(input: BuildInput): { state: VariablesState; places: Map<string, Place>; targets: Map<string, Place>; opens: Map<string, { file: string; line: number }> } {
    const { info, profile } = input;
    const levels = info.levels.length ? info.levels : [info.root];
    const places = new Map<string, Place>();
    const opens = new Map<string, { file: string; line: number }>();
    const secretNames = new Set(input.secrets.map((s) => s.name));

    const cell = (name: string, src: VariableSourceInfo): VarCell => {
        // A name listed as a secret is masked wherever it is, also in a plain .env.
        const id = [name, src.kind, src.source, src.file ?? ''].join('\u0000');
        const place = placeOf(src, name);
        const secret = src.secret || secretNames.has(name) || (src.kind === 'system' && src.value === '<secret>');
        if (place) {
            places.set(id, place);
        }
        if (src.file) {
            opens.set(id, { file: src.file, line: src.line });
        }
        const file = src.file ? path.basename(src.file) : 'environment';
        const broken = !!src.file && input.broken.includes(src.file);
        const editable = !!place && src.kind !== 'cache' && !broken;
        return {
            id, name, value: secret ? '' : src.value, where: file, whereFull: src.file ? shownPath(src.file, levels) : `HURL_${secret ? 'SECRET' : 'VARIABLE'}_${name}`,
            ...(secret ? { secret: true, set: true } : {}),
            editable, canDelete: !!place && !broken, canRename: editable, canOpen: !!src.file
        };
    };

    const groups = new Map<string, VarGroup>();
    const put = (g: Omit<VarGroup, 'rows'>, row: VarRow) => {
        const group = groups.get(g.id) ?? { ...g, rows: [] };
        group.rows.push(row);
        groups.set(g.id, group);
    };
    const groupOf = (src: VariableSourceInfo): Omit<VarGroup, 'rows'> => {
        if (src.kind === 'option' || src.kind === 'capture') {
            return { id: 'files', title: 'Set by requests', detail: '[Options] and [Captures] in .hurl files', icon: 'file-code', readOnly: 'Set while a file runs. Edit it in the .hurl file.', collapsed: true };
        }
        if (src.kind === 'cache') {
            return { id: 'cache', title: 'Captured values', detail: '.env.cache, from the last runs', icon: 'history', readOnly: 'Written by runs. Run the request again to change it.', collapsed: true };
        }
        if (src.kind === 'system') {
            return { id: 'system', title: 'Environment', detail: 'HURL_VARIABLE_* of your system', icon: 'terminal', readOnly: 'Set in your operating system or shell. Change it there, then restart VS Code.' };
        }
        if (src.kind === 'selected-profile') {
            return { id: 'profile', title: `Profile ${profileName(src.source)}`, detail: 'wins over every level', icon: 'server-environment' };
        }
        if (src.kind === 'profile' || !src.dir) {
            return { id: 'unused', title: 'Not in use', detail: 'only in other profiles or env files runs don\'t read', icon: 'circle-slash' };
        }
        const i = levels.indexOf(src.dir);
        const where = shownPath(path.join(src.dir, '.hurl'), levels);
        return i <= 0
            ? { id: 'level0', title: 'This project', detail: where, icon: 'folder-library' }
            : { id: `level${i}`, title: `Inherited from ${path.basename(src.dir)}`, detail: where, icon: 'type-hierarchy-super' };
    };
    const other = (name: string, src: VariableSourceInfo): OtherCell => {
        const c = cell(name, src);
        if (src.dir && src.dir !== levels[0]) {
            // `.env` alone would read as this project's.
            c.where = `${path.basename(src.dir)}/${c.where}`;
        }
        if (src.kind === 'profile') {
            return { ...c, relation: 'profile', note: profileName(src.source) };
        }
        return { ...c, relation: src.kind !== 'system' && !src.dir ? 'unused' : 'overridden' };
    };

    const secretSources = new Map<string, VariableSourceInfo[]>();
    for (const v of info.variables) {
        const fromFiles = v.sources.filter((s) => s.kind === 'option' || s.kind === 'capture');
        const inFiles = [...new Set(fromFiles.flatMap((s) => (s.file ? [shownPath(s.file, levels)] : [])))];
        // The server also lists names under `requiredSecrets`, which hold no value there.
        const required = v.sources.filter((s) => {
            const place = s.kind === 'secret' ? placeOf(s, v.name) : undefined;
            return place?.kind === 'json' && !hasValue(input.read(place.file), place, v.name);
        });
        const stored = v.sources.filter((s) => !fromFiles.includes(s) && !required.includes(s));
        if (secretNames.has(v.name) || required.length || stored.some((s) => s.secret || (s.kind === 'system' && s.value === '<secret>'))) {
            secretSources.set(v.name, stored);
            continue;
        }
        const [first, ...rest] = stored.length ? stored : fromFiles;
        if (!first) {
            continue;
        }
        const outside = first.kind === 'system' || (!!first.dir && first.dir !== levels[0] && first.kind !== 'cache');
        put(groupOf(first), {
            ...cell(v.name, first),
            others: stored.length ? inOrder(rest.map((s) => other(v.name, s))) : [],
            inFiles: stored.length ? inFiles : [],
            canOverride: outside
        });
    }

    // Secrets: the keychain's (or a missing one) first, then other places that hold one.
    const names = [...new Set([...input.secrets.map((s) => s.name), ...secretSources.keys()])].sort((a, b) => a.localeCompare(b));
    for (const name of names) {
        const owner = input.secrets.find((s) => s.name === name)?.owner;
        const others = (secretSources.get(name) ?? []).map((s) => other(name, s));
        const id = `${name}\u0000keychain`;
        const root = owner ?? levels[0];
        places.set(id, { kind: 'keychain', root });
        const elsewhere = !owner && others.find((o) => o.relation === 'overridden');
        const row: VarCell = elsewhere || {
            id, name, value: '', secret: true, set: !!owner, where: 'keychain',
            whereFull: owner && owner !== levels[0] ? `OS keychain, for ${path.basename(owner)}` : 'OS keychain',
            editable: true, canDelete: !!owner, canRename: false, canOpen: false
        };
        put({ id: 'secrets', title: 'Secrets', detail: 'values are never shown', icon: 'key' },
            { ...row, others: others.filter((o) => o.id !== row.id), inFiles: [], canOverride: !row.editable });
    }

    const order = ['profile', ...levels.map((_, i) => `level${i}`), 'secrets', 'system', 'cache', 'files', 'unused'];
    const targets = new Map<string, Place>();
    const list: AddTarget[] = [];
    const target = (group: string, label: string, place: Place) => {
        const id = String(targets.size);
        targets.set(id, place);
        list.push({ id, label, group, ...(place.kind === 'keychain' ? { secret: true } : {}) });
    };
    levels.forEach((dir, i) => {
        const hurl = path.join(dir, '.hurl');
        const group = i === 0 ? 'This project' : `Inherited level: ${path.basename(dir)}`;
        target(group, '.env', { kind: 'env', file: path.join(hurl, '.env') });
        target(group, '.env.local (only on this machine)', { kind: 'env', file: path.join(hurl, '.env.local') });
        target(group, 'settings.json', { kind: 'json', file: path.join(hurl, 'settings.json'), path: ['variables', 'inline'] });
        if (i === 0) {
            for (const p of input.profiles) {
                target('Only with a profile', p, { kind: 'json', file: path.join(hurl, 'settings.json'), path: ['profiles', p, 'variables'] });
            }
        }
    });
    target('Secret', 'OS keychain', { kind: 'keychain', root: levels[0] });

    return {
        state: {
            root: info.root,
            projects: input.projects.map((root) => ({ root, label: path.basename(root) })),
            profile, profiles: input.profiles,
            groups: order.flatMap((id) => groups.get(id) ?? []),
            targets: list,
            broken: input.broken.map((f) => shownPath(f, levels)),
            lastChange: input.lastChange
        },
        places, targets, opens
    };
}

/** The place `name` gets at an add target, which names only the container. */
export function placeAt(target: Place, name: string): Place {
    return target.kind === 'json' ? { ...target, path: [...target.path, name] } : target;
}

/** True when settings.json text can't be read, so an edit could make it worse. */
export function jsonBroken(text: string): boolean {
    const errors: ParseError[] = [];
    parse(text.replace(/^\uFEFF/, ''), errors, { allowTrailingComma: true });
    return text.trim() !== '' && errors.length > 0;
}

/** Whether `text` sets the variable at `place`. */
export function hasValue(text: string, place: Place, name: string): boolean {
    if (place.kind === 'json') {
        const tree = parseTree(text.replace(/^\uFEFF/, ''), [], { allowTrailingComma: true });
        return !!tree && !!findNodeAtLocation(tree, place.path);
    }
    return removeDotenv(text, name) !== text;
}

function editJson(text: string, p: string[], value: unknown): string {
    const bom = text.startsWith('\uFEFF') ? '\uFEFF' : '';
    const base = text.slice(bom.length).trim() ? text.slice(bom.length) : '{}\n';
    if (jsonBroken(base)) {
        throw new Error('settings.json has a syntax error. Fix it first, so this edit can\'t make it worse.');
    }
    return bom + applyEdits(base, modify(base, p, value, jsonEditOptions(base)));
}

/** `text` with the value at `place` set. Throws with a message for the user when it can't be. */
export function setValue(text: string, place: Place, name: string, value: string): string {
    if (place.kind === 'env') {
        const problem = dotenvProblem(value);
        if (problem) {
            throw new Error(problem);
        }
        return setDotenv(text, name, value);
    }
    if (place.kind === 'json') {
        const tree = parseTree(text.replace(/^\uFEFF/, ''), [], { allowTrailingComma: true });
        const node = tree && findNodeAtLocation(tree, place.path);
        const old: unknown = node && getNodeValue(node);
        // A number kept as text ("42") stays text; other values are typed as they read.
        const keepText = typeof old === 'string' && typeof typedValue(old) !== 'string';
        const typed = typedValue(value);
        return editJson(text, place.path, keepText || typed === null ? value : typed);
    }
    return text;
}

/** `text` without the value at `place`. */
export function removeValue(text: string, place: Place, name: string): string {
    return place.kind === 'env' ? removeDotenv(text, name) : place.kind === 'json' ? editJson(text, place.path, undefined) : text;
}

/** `text` with the variable at `place` renamed. Throws when the new name is taken there. */
export function renameValue(text: string, place: Place, from: string, to: string): string {
    if (place.kind === 'keychain') {
        return text;
    }
    const target: Place = place.kind === 'json' ? { ...place, path: [...place.path.slice(0, -1), to] } : place;
    if (hasValue(text, target, to)) {
        throw new Error(`${to} is already set in ${path.basename(place.file)}.`);
    }
    if (place.kind === 'env') {
        return renameDotenv(text, from, to);
    }
    // Only the key changes, so the value keeps its place, formatting and comments.
    const bom = text.startsWith('\uFEFF') ? 1 : 0;
    const tree = parseTree(text.slice(bom), [], { allowTrailingComma: true });
    const key = tree && findNodeAtLocation(tree, place.path)?.parent?.children?.[0];
    if (!key || jsonBroken(text)) {
        throw new Error('settings.json changed or has a syntax error. Refresh and try again.');
    }
    return text.slice(0, bom + key.offset) + JSON.stringify(to) + text.slice(bom + key.offset + key.length);
}

/** Why `name` can't be a variable, or undefined when it can. */
export function nameProblem(name: string): string | undefined {
    if (/^(newUuid|newDate|getEnv)$/.test(name)) {
        return `${name} is a Hurl function; use another name.`;
    }
    return /^[A-Za-z_][A-Za-z0-9_-]*$/.test(name) ? undefined : 'Use letters, digits, - and _, not starting with a digit.';
}
