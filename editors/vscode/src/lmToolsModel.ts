/**
 * Pure parts of the editor tools offered to VS Code's agents (no `vscode` import, so they
 * are unit-tested with plain mocha).
 */
import { entryAtLine, parseEntries } from './model';

export const LM_TOOL_CURRENT = 'hurl_currentRequest';
export const LM_TOOL_SHOW = 'hurl_showResponse';

export interface RequestAtCursor {
    /** 1-based line of the request line. */
    line: number;
    method: string;
    url: string;
    name?: string;
    /** The request's text: its comments (`# @name`, hooks), request and response sections. */
    text: string;
}

/** The request at (or right below a comment block at) 0-based `line0` of `text`. */
export function requestAt(text: string, line0: number): RequestAtCursor | undefined {
    const entries = parseEntries(text);
    const e = entryAtLine(entries, line0, text);
    if (!e) {
        return undefined;
    }
    const lines = text.split(/\r?\n/);
    let start = e.line;
    while (start > 0 && lines[start - 1].trim().startsWith('#')) {
        start--;
    }
    let name: string | undefined;
    for (let i = start; i < e.line; i++) {
        const m = /^\s*#\s*@name\s+(\S+)/.exec(lines[i]);
        if (m) {
            name = m[1];
        }
    }
    // The comment block of the next request belongs to it, not to this one.
    let end = e.endLine;
    while (end > e.line && (lines[end].trim() === '' || lines[end].trim().startsWith('#'))) {
        end--;
    }
    return { line: e.line + 1, method: e.method, url: e.url, name, text: lines.slice(start, end + 1).join('\n') };
}

/** The 1-based request line for a `# @name`, or for a 1-based line inside a request. */
export function findRequestLine(text: string, opts: { line?: number; name?: string }): number | undefined {
    const entries = parseEntries(text);
    if (opts.name !== undefined) {
        const lines = text.split(/\r?\n/);
        for (const e of entries) {
            for (let i = e.line - 1; i >= 0 && lines[i].trim().startsWith('#'); i--) {
                if (new RegExp(`^\\s*#\\s*@name\\s+${opts.name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\s*$`).test(lines[i])) {
                    return e.line + 1;
                }
            }
        }
        return undefined;
    }
    if (opts.line !== undefined) {
        const e = entryAtLine(entries, opts.line - 1, text);
        return e ? e.line + 1 : undefined;
    }
    return entries[0] ? entries[0].line + 1 : undefined;
}
