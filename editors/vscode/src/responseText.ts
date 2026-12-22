/**
 * Pure helpers that turn a response into the text of a read-only editor document: for
 * "Open in Editor" (the body alone, in its own language) and for diffs (status and headers
 * as comments above the body, so both stay highlighted). No `vscode` import, so these are
 * unit-tested with plain mocha.
 */
import { parseJson } from './json';
import { bodyKind, formatBytes } from './responseBody';

interface Header { name: string; value: string }
interface TextResult {
    calls: { response: { status: number; headers: Header[]; bodyText?: string; bodyBase64?: string } }[];
}

export interface ResponseText {
    text: string;
    /** File extension for the document, which picks its language (json, jsonc, xml, html, txt). */
    ext: string;
}

/** Indents well-formed-looking XML; returns the text unchanged when it can't. */
export function prettyXml(xml: string): string {
    const tokens = xml.replace(/>\s+</g, '><').trim().match(/<!\[CDATA\[[\s\S]*?\]\]>|<!--[\s\S]*?-->|<[^>]+>|[^<]+/g);
    if (!tokens) {
        return xml;
    }
    const out: string[] = [];
    let depth = 0;
    const pad = () => '  '.repeat(Math.max(depth, 0));
    for (let i = 0; i < tokens.length; i++) {
        const t = tokens[i];
        if (/^<\//.test(t)) {
            depth--;
            out.push(pad() + t);
        } else if (/^<[^!?][^>]*[^/]>$|^<[A-Za-z]>$/.test(t)) {
            // <a>text</a> stays on one line.
            const text = tokens[i + 1];
            const close = tokens[i + 2];
            if (text !== undefined && !text.startsWith('<') && close?.startsWith('</')) {
                out.push(pad() + t + text.trim() + close);
                i += 2;
                continue;
            }
            out.push(pad() + t);
            depth++;
        } else if (t.startsWith('<')) {
            out.push(pad() + t);
        } else if (t.trim()) {
            out.push(pad() + t.trim());
        }
    }
    return depth === 0 ? out.join('\n') : xml;
}

/** The body as text in its language, with an extension; binary and missing bodies become a note. */
export function responseBody(result: TextResult): ResponseText {
    const res = result.calls.at(-1)?.response;
    if (!res) {
        return { text: '(no response)', ext: 'txt' };
    }
    const type = res.headers.find((h) => h.name.toLowerCase() === 'content-type')?.value ?? '';
    if (res.bodyBase64 !== undefined) {
        const size = formatBytes(Buffer.from(res.bodyBase64, 'base64').length);
        return { text: `(binary body, ${size}${type ? `, ${type}` : ''}: not shown as text. Use Save Body… to keep it.)`, ext: 'txt' };
    }
    if (res.bodyText === undefined) {
        const length = res.headers.find((h) => h.name.toLowerCase() === 'content-length')?.value;
        return { text: `(body not kept${length ? `: ${formatBytes(Number(length))}` : ''}. Large and binary bodies stay out of the cache and history.)`, ext: 'txt' };
    }
    const text = res.bodyText;
    const kind = bodyKind(type, text);
    if (kind === 'json') {
        try {
            return { text: JSON.stringify(parseJson(text), null, 2), ext: 'json' };
        } catch {
            return { text, ext: 'txt' };
        }
    }
    if (kind === 'xml') {
        return { text: prettyXml(text), ext: 'xml' };
    }
    if (kind === 'html') {
        return { text, ext: 'html' };
    }
    return { text, ext: 'txt' };
}

/**
 * Status, headers and body for a diff. The head is written as comments of the body's
 * language (JSON becomes JSON with comments), so the document still highlights cleanly.
 */
export function responseForDiff(result: TextResult): ResponseText {
    const res = result.calls.at(-1)?.response;
    const body = responseBody(result);
    // The cache keeps no HTTP version, so the status line leaves it out on both sides.
    const head = res ? [`HTTP ${res.status}`, ...res.headers.map((h) => `${h.name}: ${h.value}`)] : ['(no response)'];
    if (body.ext === 'json') {
        return { text: [...head.map((l) => `// ${l}`), '', body.text].join('\n'), ext: 'jsonc' };
    }
    if (body.ext === 'xml' || body.ext === 'html') {
        return { text: ['<!--', ...head.map((l) => `  ${l.replace(/--/g, '- -')}`), '-->', body.text].join('\n'), ext: body.ext };
    }
    return { text: res ? [...head, '', body.text].join('\n') : head[0], ext: 'txt' };
}

/** Every response of a run, one after another, for comparing two runs of a file. */
export function runForDiff(entries: (TextResult & { line: number; request?: string })[]): ResponseText {
    const parts = entries.map((e) => {
        const call = e.calls.at(-1) as (TextResult['calls'][number] & { request?: { method: string; url: string } }) | undefined;
        const title = call?.request ? `${call.request.method} ${call.request.url}` : e.request ?? '';
        return [`### line ${e.line}${title ? `: ${title}` : ''}`, responseForDiff(e).text].join('\n');
    });
    return { text: parts.join('\n\n'), ext: 'txt' };
}

/**
 * The query parameters a request was sent with, decoded: Hurl's `query_string` when the
 * report has it, else the ones in the URL.
 */
export function queryRows(request: { url: string; query_string?: Header[] } | undefined): [string, string][] {
    if (!request) {
        return [];
    }
    if (request.query_string && request.query_string.length > 0) {
        return request.query_string.map((q) => [q.name, q.value]);
    }
    const q = request.url.indexOf('?');
    if (q < 0) {
        return [];
    }
    const search = request.url.slice(q + 1).split('#')[0];
    return [...new URLSearchParams(search)];
}
