/**
 * Pure helpers over a response body: how to show it and how to save it. No `vscode`
 * import, so these are unit-tested with plain mocha.
 */

interface Header { name: string; value: string }
interface BodyResult {
    calls: { response: { headers: Header[]; bodyText?: string; bodyBase64?: string } }[];
}

/** How the response viewer shows a body. */
export type BodyKind = 'json' | 'xml' | 'html' | 'text' | 'image' | 'binary';

/** The kind of a body from its Content-Type and, when that says little, its first bytes. */
export function bodyKind(contentType: string, text: string | undefined): BodyKind {
    const t = contentType.toLowerCase().split(';')[0].trim();
    if (text === undefined) {
        return t.startsWith('image/') ? 'image' : 'binary';
    }
    if (t.includes('json')) {
        return 'json';
    }
    if (t.includes('html')) {
        return 'html';
    }
    // application/xml, text/xml, application/soap+xml, application/atom+xml, image/svg+xml...
    if (t.endsWith('/xml') || t.endsWith('+xml')) {
        return 'xml';
    }
    if (!t || t === 'text/plain' || t === 'application/octet-stream') {
        const head = text.trimStart();
        if (/^[[{]/.test(head)) {
            return 'json';
        }
        if (/^<!doctype html|^<html[\s>]/i.test(head)) {
            return 'html';
        }
        if (head.startsWith('<?xml') || /^<[A-Za-z_][\w.:-]*[\s/>]/.test(head)) {
            return 'xml';
        }
    }
    return 'text';
}

/** The last call's response body as bytes, or undefined when there is none. */
export function responseBytes(result: BodyResult): Uint8Array | undefined {
    const res = result.calls.at(-1)?.response;
    if (res?.bodyBase64 !== undefined) {
        return Buffer.from(res.bodyBase64, 'base64');
    }
    if (res?.bodyText) {
        return Buffer.from(res.bodyText, 'utf8');
    }
    return undefined;
}

const EXTENSIONS: Record<string, string> = {
    'application/json': 'json', 'application/xml': 'xml', 'text/xml': 'xml', 'text/html': 'html',
    'text/plain': 'txt', 'text/csv': 'csv', 'application/pdf': 'pdf', 'application/zip': 'zip',
    'application/gzip': 'gz', 'image/png': 'png', 'image/jpeg': 'jpg', 'image/gif': 'gif',
    'image/webp': 'webp', 'image/svg+xml': 'svg', 'application/yaml': 'yaml', 'text/yaml': 'yaml',
    'application/javascript': 'js', 'text/css': 'css', 'application/octet-stream': 'bin'
};

/**
 * A file name for saving a body: the server's Content-Disposition filename when it gives
 * one, else `response.<ext>` from the Content-Type.
 */
export function bodyFileName(headers: Header[]): string {
    const get = (n: string) => headers.find((h) => h.name.toLowerCase() === n)?.value ?? '';
    const disposition = get('content-disposition');
    const star = /filename\*\s*=\s*(?:UTF-8|utf-8)?''([^;]+)/.exec(disposition);
    const plain = /filename\s*=\s*"?([^";]+)"?/.exec(disposition);
    let name = '';
    try {
        name = star ? decodeURIComponent(star[1].trim()) : plain?.[1].trim() ?? '';
    } catch {
        name = plain?.[1].trim() ?? '';
    }
    // Never let a server pick a folder.
    name = name.split(/[\\/]/).pop()!.replace(/^\.+/, '');
    if (name) {
        return name;
    }
    const type = get('content-type').toLowerCase().split(';')[0].trim();
    const ext = EXTENSIONS[type] ?? (type.endsWith('+json') ? 'json' : type.endsWith('+xml') ? 'xml' : type.startsWith('text/') ? 'txt' : 'bin');
    return `response.${ext}`;
}

export function formatBytes(n: number): string {
    if (n < 1024) {
        return `${n} bytes`;
    }
    return n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KB` : `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

/** A classic hex dump (offset, 16 bytes in hex, ASCII) of at most `limit` bytes. */
export function hexDump(bytes: Uint8Array, limit = 4096): string {
    const lines: string[] = [];
    const end = Math.min(bytes.length, limit);
    for (let off = 0; off < end; off += 16) {
        const row = Array.from(bytes.subarray(off, Math.min(off + 16, end)));
        const hex = row.map((b) => b.toString(16).padStart(2, '0')).join(' ');
        const ascii = row.map((b) => (b >= 0x20 && b < 0x7f ? String.fromCharCode(b) : '.')).join('');
        lines.push(`${off.toString(16).padStart(8, '0')}  ${hex.padEnd(47)}  ${ascii}`);
    }
    return lines.join('\n');
}
