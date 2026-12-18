/**
 * Edits to a project's files that keep them hand-editable: dotenv lines are changed in
 * place (comments and order kept), and settings.json is edited with jsonc-parser, so
 * formatting and comments survive. Pure, so it is unit tested without VS Code.
 */
import { applyEdits, FormattingOptions, modify, parse } from 'jsonc-parser';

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

/** A dotenv value, quoted when it would not survive unquoted. */
export function dotenvValue(value: string): string {
    return /^[A-Za-z0-9_./:@+-]*$/.test(value) ? value : JSON.stringify(value);
}

function dotenvLineIndex(lines: string[], name: string): number {
    return lines.findIndex((l) => {
        const t = l.trim().replace(/^export\s+/, '');
        return !t.startsWith('#') && t.slice(0, t.indexOf('=')).trim() === name && t.includes('=');
    });
}

/** Sets `name` in dotenv text: replaces its line, or appends one. */
export function setDotenv(text: string, name: string, value: string): string {
    const lines = text.length ? text.replace(/\r?\n$/, '').split(/\r?\n/) : [];
    const line = `${name}=${dotenvValue(value)}`;
    const i = dotenvLineIndex(lines, name);
    if (i >= 0) {
        lines[i] = line;
    } else {
        lines.push(line);
    }
    return lines.join('\n') + '\n';
}

/** Removes `name`'s line from dotenv text. */
export function removeDotenv(text: string, name: string): string {
    const lines = text.replace(/\r?\n$/, '').split(/\r?\n/);
    const i = dotenvLineIndex(lines, name);
    if (i >= 0) {
        lines.splice(i, 1);
    }
    return lines.length && !(lines.length === 1 && lines[0] === '') ? lines.join('\n') + '\n' : '';
}

/** Renames `from` to `to` in dotenv text, keeping its value and position. */
export function renameDotenv(text: string, from: string, to: string): string {
    const lines = text.replace(/\r?\n$/, '').split(/\r?\n/);
    const i = dotenvLineIndex(lines, from);
    if (i >= 0) {
        lines[i] = lines[i].replace(from, to);
    }
    return lines.join('\n') + '\n';
}

/** Where a settings.json variable lives: shared, or under a profile. */
export type SettingsScope = { profile?: string };

function varPath(scope: SettingsScope, name: string): (string | number)[] {
    return scope.profile ? ['profiles', scope.profile, 'variables', name] : ['variables', 'inline', name];
}

function edit(text: string, path: (string | number)[], value: unknown): string {
    const base = text.trim() ? text : '{}\n';
    return applyEdits(base, modify(base, path, value, jsonEditOptions(base)));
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

/** Parses a value typed in an input box: JSON numbers, booleans and null stay typed. */
export function typedValue(input: string): unknown {
    if (/^(-?\d+(\.\d+)?|true|false|null)$/.test(input.trim())) {
        return JSON.parse(input.trim());
    }
    return input;
}

export function setSettingsVariable(text: string, scope: SettingsScope, name: string, value: unknown): string {
    return edit(text, varPath(scope, name), value);
}

export function removeSettingsVariable(text: string, scope: SettingsScope, name: string): string {
    return edit(text, varPath(scope, name), undefined);
}

export function renameSettingsVariable(text: string, scope: SettingsScope, from: string, to: string): string {
    const value = settingsVariables(text, scope)[from];
    return setSettingsVariable(removeSettingsVariable(text, scope, from), scope, to, value);
}

export function addProfile(text: string, name: string): string {
    return edit(text, ['profiles', name], readSettingsJson(text).profiles?.[name] ?? { variables: {} });
}

export function removeProfile(text: string, name: string): string {
    return edit(text, ['profiles', name], undefined);
}

export function renameProfile(text: string, from: string, to: string): string {
    const value = readSettingsJson(text).profiles?.[from];
    return edit(edit(text, ['profiles', from], undefined), ['profiles', to], value ?? { variables: {} });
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
