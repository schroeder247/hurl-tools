/**
 * The settings page's model: what `hurl-tools settings --json` reports, and the edits that
 * put a value in a `settings.json`. No `vscode` import.
 */
import { edit, readSettingsJson } from './projectEdit';

export type SettingKind = 'boolean' | 'integer' | 'number' | 'string' | 'enum' | 'list' | 'credential' | 'map' | 'object';

export interface SetEntry {
    /** Index into `SettingsReport.layers`. */
    layer: number;
    value: unknown;
    /** A secret written in the file: its text stays there. */
    hidden?: boolean;
    /** 0-based line in the layer's file. */
    line: number;
}

export interface Setting {
    key: string;
    path: string[];
    /** Its place under `profiles.<name>`, when a profile can set it. */
    profilePath?: string[];
    title: string;
    section: string;
    group?: string;
    kind: SettingKind;
    description: string;
    default?: unknown;
    enum?: string[];
    enumDescriptions?: string[];
    minimum?: number;
    maximum?: number;
    pattern?: string;
    example?: string;
    /** The auth methods that use it (`oauth2 password`: with that flow); missing for all. */
    methods?: string[];
    /** Lists of every level add up. */
    addsUp?: boolean;
    sensitive?: boolean;
    value?: unknown;
    hidden?: boolean;
    /** The layer the value in use comes from; missing for the default. */
    from?: number;
    set: SetEntry[];
}

export interface SettingsLayer {
    /** 0 for the project, 1 for the level above it, and so on. */
    level: number;
    dir: string;
    file: string;
    profile?: string;
    active: boolean;
}

/** What `hurl-tools settings --json` prints. */
export interface SettingsReport {
    version: number;
    root: string;
    profile: string | null;
    profiles: string[];
    layers: SettingsLayer[];
    broken: string[];
    sections: { id: string; title: string }[];
    settings: Setting[];
}

/** What the page draws: the report, and what only the extension knows. */
export interface SettingsState extends SettingsReport {
    projects: { root: string; label: string }[];
    /** Names for `layers`, one each. */
    places: { id: string; label: string; file: string }[];
    /** The order of the tabs: indexes into `places`. It stays the same whichever profile is in use. */
    tabs: number[];
    lastChange?: string;
}

/** A layer's name that stays the same when others come and go. */
export const placeId = (l: SettingsLayer): string => `${l.level}:${l.profile ?? ''}`;

/** Why `value` can't be saved in `s`, for the user. */
export function valueProblem(s: Setting, value: unknown): string | undefined {
    const text = (v: unknown) => typeof v === 'string' && v.trim() !== '';
    switch (s.kind) {
        case 'boolean':
            return typeof value === 'boolean' ? undefined : 'Use true or false.';
        case 'integer':
        case 'number': {
            if (typeof value !== 'number' || !Number.isFinite(value) || (s.kind === 'integer' && !Number.isSafeInteger(value))) {
                return s.kind === 'integer' ? 'Type a whole number.' : 'Type a number.';
            }
            if (s.minimum !== undefined && value < s.minimum) {
                return `The lowest value is ${s.minimum}.`;
            }
            return s.maximum !== undefined && value > s.maximum ? `The highest value is ${s.maximum}.` : undefined;
        }
        case 'enum':
            return s.enum?.includes(value as string) ? undefined : `Use one of ${s.enum?.join(', ')}.`;
        case 'string':
            return text(value) ? undefined : 'Type a value, or reset it.';
        case 'list': {
            if (!Array.isArray(value) || !value.length || !value.every(text)) {
                return 'Type at least one line, or reset it.';
            }
            const odd = s.pattern && value.find((v) => !new RegExp(s.pattern!).test(v as string));
            return odd ? `"${odd}" isn't a valid name here.` : undefined;
        }
        case 'credential': {
            const v = value as { secret?: unknown; env?: unknown };
            if (text(value)) {
                return undefined;
            }
            if (v && typeof v === 'object' && Object.keys(v).length === 1 && (text(v.secret) || text(v.env))) {
                return /^[A-Za-z_][A-Za-z0-9_-]*$/.test(String(v.secret ?? v.env)) ? undefined : 'A name has letters, digits, _ and -.';
            }
            return 'Type a value, or reset it.';
        }
        default:
            return 'Edit this one in settings.json.';
    }
}

/** Where `s` goes in the file of `layer`; undefined when a profile can't hold it. */
export function pathIn(s: Setting, layer: SettingsLayer): string[] | undefined {
    return layer.profile === undefined ? s.path : s.profilePath && ['profiles', layer.profile, ...s.profilePath];
}

function valueAt(json: unknown, path: string[]): unknown {
    return path.reduce<unknown>((v, p) => (v && typeof v === 'object' ? (v as Record<string, unknown>)[p] : undefined), json);
}

/** settings.json `text` with `value` at `path`. */
export function putSetting(text: string, path: string[], value: unknown): string {
    // `"auth": "none"` has no keys: the object form takes its place.
    for (let i = 1; i < path.length; i++) {
        const v = valueAt(readSettingsJson(text), path.slice(0, i));
        if (v !== undefined && (v === null || typeof v !== 'object' || Array.isArray(v))) {
            const whole = path.slice(i).reduceRight<unknown>((inner, p) => ({ [p]: inner }), value);
            return edit(text, path.slice(0, i), whole);
        }
    }
    return edit(text, path, value);
}

/** settings.json `text` without the value at `path`, nor the sections that leaves empty. */
export function dropSetting(text: string, path: string[]): string {
    const json = readSettingsJson(text);
    // `"auth": "none"` counts as its method.
    if (path[path.length - 1] === 'method' && typeof valueAt(json, path.slice(0, -1)) === 'string') {
        return edit(text, path.slice(0, -1), undefined);
    }
    if (valueAt(json, path) === undefined) {
        return text;
    }
    // A profile stays, even with nothing in it.
    const top = path[0] === 'profiles' ? 3 : 1;
    let at = path.length;
    while (at > top) {
        const parent = valueAt(json, path.slice(0, at - 1)) as Record<string, unknown>;
        if (Object.keys(parent).length > 1) {
            break;
        }
        at--;
    }
    return edit(text, path.slice(0, at), undefined);
}
