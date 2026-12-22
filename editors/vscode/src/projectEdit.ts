/**
 * Edits to a project's files that keep them hand-editable: dotenv lines are changed in
 * place (comments and order kept), and settings.json is edited with jsonc-parser, so
 * formatting and comments survive. Pure, so it is unit tested without VS Code.
 */
import { applyEdits, findNodeAtLocation, FormattingOptions, modify, parse, ParseError, parseTree } from 'jsonc-parser';

/**
 * How to format an edit to JSON `text` so it matches the file: its own indentation and line
 * ends. A file written on one line stays on one line (a minimal edit, so the diff is one
 * key), and an empty one gets two spaces, as `hurl-tools init` writes.
 */
export function jsonEditOptions(text: string): { formattingOptions?: FormattingOptions } {
    const eol = text.includes('\r\n') ? '\r\n' : '\n';
    const m = /\n([ \t]+)["}\]]/.exec(text);
    if (m) {
        const tabs = m[1].startsWith('\t');
        return { formattingOptions: { insertSpaces: !tabs, tabSize: tabs ? 1 : m[1].length, eol } };
    }
    const body = text.trim();
    return body.includes('"') && !body.includes('\n') ? {} : { formattingOptions: { insertSpaces: true, tabSize: 2, eol } };
}

/** Why a dotenv line can't hold `value`, or undefined when it can. */
export function dotenvProblem(value: string): string | undefined {
    return /[\r\n]/.test(value) ? 'A .env line can\'t hold a value over several lines. Put it in settings.json.' : undefined;
}

/**
 * A dotenv value, quoted when it would not survive unquoted (spaces, `#`, `007`).
 * Runs strip one pair of quotes and read no escapes, so quotes and backslashes inside
 * are written as they are.
 */
export function dotenvValue(value: string): string {
    return /^[A-Za-z0-9_./:@+-]*$/.test(value) && !numberLosesText(value) ? value : `"${value}"`;
}

/**
 * Text that Hurl reads as a number of another text: `007`, `1.10`, too many digits, a short
 * commit hash such as `1234e56`, `nan`.
 */
function numberLosesText(value: string): boolean {
    if (/^[+-]?(inf|infinity|nan)$/i.test(value) || /^[+-]?(\d+\.?\d*|\.\d+)[eE][+-]?\d+$/.test(value)) {
        return true;
    }
    return /^[+-]?(\d+\.?\d*|\.\d+)$/.test(value) && String(Number(value)) !== value;
}

const DOTENV_LINE = /^(\s*(?:export\s+)?)([^=#\s][^=]*?)(\s*=\s*)(.*?)\s*$/;

/** The lines that set `name`; the last one is the value runs use. */
function dotenvLines(lines: string[], name: string): number[] {
    return lines.flatMap((l, i) => (DOTENV_LINE.exec(l.replace(/^\uFEFF/, ''))?.[2] === name ? [i] : []));
}

/** Text as lines without the final line end, and how to put them back. */
function splitLines(text: string): { lines: string[]; join: (lines: string[]) => string } {
    const eol = text.includes('\r\n') ? '\r\n' : '\n';
    const lines = text.length ? text.replace(/\r?\n$/, '').split(/\r?\n/) : [];
    return { lines, join: (l) => (l.length && !(l.length === 1 && l[0] === '') ? l.join(eol) + eol : '') };
}

/**
 * Sets `name` in dotenv text: changes the value on the line runs read it from, or appends
 * a line. `export`, spacing, line ends and the quotes around a quoted value are kept.
 */
export function setDotenv(text: string, name: string, value: string): string {
    const { lines, join } = splitLines(text);
    const i = dotenvLines(lines, name).pop();
    if (i === undefined) {
        lines.push(`${name}=${dotenvValue(value)}`);
        return join(lines);
    }
    const [, lead, , eq, old] = DOTENV_LINE.exec(lines[i])!;
    // A quoted number or boolean is text: it stays quoted, so it stays text.
    const quoted = /^(['"]).*\1$/.test(old) && old.length > 1;
    lines[i] = `${lead}${name}${eq}${quoted ? old[0] + value + old[0] : dotenvValue(value)}`;
    return join(lines);
}

/** Removes every line that sets `name` from dotenv text. */
export function removeDotenv(text: string, name: string): string {
    const { lines, join } = splitLines(text);
    const drop = new Set(dotenvLines(lines, name));
    return drop.size ? join(lines.filter((_, i) => !drop.has(i))) : text;
}

/** Renames `from` to `to` in dotenv text, keeping its value and position. */
export function renameDotenv(text: string, from: string, to: string): string {
    const { lines, join } = splitLines(text);
    for (const i of dotenvLines(lines, from)) {
        const lead = DOTENV_LINE.exec(lines[i])![1];
        lines[i] = lead + to + lines[i].slice(lead.length + from.length);
    }
    return join(lines);
}

/** Where a settings.json variable lives: shared, or under a profile. */
export type SettingsScope = { profile?: string };

function varPath(scope: SettingsScope, name: string): (string | number)[] {
    return scope.profile ? ['profiles', scope.profile, 'variables', name] : ['variables', 'inline', name];
}

/** True when settings.json text can't be read, so an edit could make it worse. */
export function jsonBroken(text: string): boolean {
    const errors: ParseError[] = [];
    parse(text.replace(/^\uFEFF/, ''), errors, { allowTrailingComma: true });
    return text.trim() !== '' && errors.length > 0;
}

/** JSON text with the value at `path` set, or removed when undefined. Throws for the user when `file` is broken. */
export function edit(text: string, path: (string | number)[], value: unknown, file = 'settings.json'): string {
    if (jsonBroken(text)) {
        throw new Error(`${file} has a syntax error. Fix it first, so this edit can't make it worse.`);
    }
    const bom = text.startsWith('\uFEFF') ? '\uFEFF' : '';
    const base = text.slice(bom.length).trim() ? text.slice(bom.length) : '{}\n';
    return bom + applyEdits(base, modify(base, path, value, jsonEditOptions(base)));
}

/** Renames the key at `path`: its value keeps its place, formatting and comments. */
export function renameKey(text: string, path: (string | number)[], to: string): string {
    const bom = text.startsWith('\uFEFF') ? 1 : 0;
    const tree = parseTree(text.slice(bom), [], { allowTrailingComma: true });
    const key = tree && findNodeAtLocation(tree, path)?.parent?.children?.[0];
    if (!key || jsonBroken(text)) {
        throw new Error('settings.json changed or has a syntax error. Refresh and try again.');
    }
    return text.slice(0, bom + key.offset) + JSON.stringify(to) + text.slice(bom + key.offset + key.length);
}

/** Reads settings.json text, tolerating comments and trailing commas. */
export function readSettingsJson(text: string): Record<string, any> {
    // JSONC like VS Code's settings: comments, trailing commas, a byte order mark.
    const value = parse((text || '{}').replace(/^\uFEFF/, ''), [], { allowTrailingComma: true });
    return value && typeof value === 'object' ? value : {};
}

/** Variables of a scope in settings.json. */
export function settingsVariables(text: string, scope: SettingsScope): Record<string, unknown> {
    const s = readSettingsJson(text);
    const vars = scope.profile ? s.profiles?.[scope.profile]?.variables : s.variables?.inline;
    return vars && typeof vars === 'object' ? vars : {};
}

/**
 * Parses a value typed in an input box: JSON numbers, booleans and null stay typed. A
 * number that JSON would change (`007`, `1.10`, more digits than it keeps) stays text.
 */
export function typedValue(input: string): unknown {
    const t = input.trim();
    if (/^(true|false|null)$/.test(t)) {
        return JSON.parse(t);
    }
    return /^-?\d+(\.\d+)?$/.test(t) && !numberLosesText(t) ? Number(t) : input;
}

export function setSettingsVariable(text: string, scope: SettingsScope, name: string, value: unknown): string {
    return edit(text, varPath(scope, name), value);
}

export function removeSettingsVariable(text: string, scope: SettingsScope, name: string): string {
    return edit(text, varPath(scope, name), undefined);
}

export function renameSettingsVariable(text: string, scope: SettingsScope, from: string, to: string): string {
    return renameKey(text, varPath(scope, from), to);
}

export function addProfile(text: string, name: string): string {
    return edit(text, ['profiles', name], readSettingsJson(text).profiles?.[name] ?? { variables: {} });
}

export function removeProfile(text: string, name: string): string {
    return edit(text, ['profiles', name], undefined);
}

export function renameProfile(text: string, from: string, to: string): string {
    return renameKey(text, ['profiles', from], to);
}

/** Adds `name` to variables.requiredSecrets, once. */
export function requireSecret(text: string, name: string): string {
    const list: unknown = readSettingsJson(text).variables?.requiredSecrets;
    const names = Array.isArray(list) ? list.filter((n): n is string => typeof n === 'string') : [];
    return names.includes(name) ? text : edit(text, ['variables', 'requiredSecrets'], [...names, name]);
}

/** Removes `name` from variables.requiredSecrets. */
export function unrequireSecret(text: string, name: string): string {
    const list: unknown = readSettingsJson(text).variables?.requiredSecrets;
    const names = Array.isArray(list) ? list.filter((n): n is string => typeof n === 'string') : [];
    return names.includes(name) ? edit(text, ['variables', 'requiredSecrets'], names.filter((n) => n !== name)) : text;
}

/** Inserts a `# @before` / `# @after` hook comment above the request at `requestLine` (0-based). */
export function attachHook(text: string, requestLine: number, phase: 'before' | 'after' | 'onError', script: string): string {
    const eol = text.includes('\r\n') ? '\r\n' : '\n';
    const lines = text.split(/\r?\n/);
    const comment = `# @${phase} ${script}`;
    // Already there among the comments right above the request?
    for (let i = requestLine - 1; i >= 0 && lines[i].trim().startsWith('#'); i--) {
        if (lines[i].trim() === comment) {
            return text;
        }
    }
    lines.splice(requestLine, 0, comment);
    return lines.join(eol);
}
