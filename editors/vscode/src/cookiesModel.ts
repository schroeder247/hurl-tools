import { By, byText } from './runLog';

/** A cookie of the project's jar, as `hurl-tools cookies --json` lists it. */
export interface Cookie {
    domain: string;
    includeSubdomains: boolean;
    path: string;
    secure: boolean;
    httpOnly: boolean;
    /** Unix seconds; 0 for a session cookie. */
    expires: number;
    name: string;
    value: string;
    expired: boolean;
    /** What set it, when a run or the editor noted it. */
    by?: By;
}

export const domainOf = (c: Cookie): string => c.domain.replace(/^\./, '');

/** The jar's cookies, sorted for a list: by domain, name and path. */
export function sortCookies(list: Cookie[]): Cookie[] {
    const key = (c: Cookie) => [domainOf(c).toLowerCase(), c.name, c.path];
    return [...list].sort((a, b) => {
        const [x, y] = [key(a), key(b)];
        const i = x.findIndex((part, n) => part !== y[n]);
        return i < 0 ? 0 : x[i] < y[i] ? -1 : 1;
    });
}

/** What the list says beside a cookie's name: `/admin · expired · login.hurl#login`. */
export function cookieNote(c: Cookie): string {
    return [
        ...(c.path !== '/' ? [c.path] : []),
        ...(c.expired ? ['expired'] : []),
        ...(c.by ? [byText(c.by)] : [])
    ].join(' · ');
}

/** Every fact about a cookie, one per line. */
export function cookieFacts(c: Cookie): [string, string][] {
    return [
        ['Value', c.value],
        ['Sent to', `${domainOf(c)}${c.path}${c.includeSubdomains ? ' and its subdomains' : ''}${c.secure ? ', HTTPS only' : ''}`],
        ['Expires', c.expires ? `${new Date(c.expires * 1000).toLocaleString()}${c.expired ? ' (expired, not sent)' : ''}` : 'never (session cookie, kept between runs)'],
        ...(c.httpOnly ? [['HttpOnly', 'yes'] as [string, string]] : []),
        ...(c.by ? [['Set by', byText(c.by).replace(/^set by /, '')] as [string, string]] : [])
    ];
}

/** Arguments of `hurl-tools cookies` that change one cookie; a new value goes through stdin. */
export const setArgs = (c: Pick<Cookie, 'domain' | 'name' | 'path'>): string[] => ['set', '--path', c.path, '--', c.domain, c.name, '-'];
export const deleteArgs = (c: Pick<Cookie, 'domain' | 'name' | 'path'>): string[] => ['delete', '--domain', c.domain, '--path', c.path, '--', c.name];

/** Why `text` can't be part of a cookie, or undefined. The tool refuses the same. */
export function cookiePartError(part: 'domain' | 'name' | 'value', text: string): string | undefined {
    // eslint-disable-next-line no-control-regex
    if (/[\x00-\x1f\x7f-\x9f]/.test(text)) {
        return 'No line breaks, tabs or other control characters';
    }
    if (part === 'value') {
        return text.includes(';') ? "A cookie's value can't contain ;" : undefined;
    }
    if (!text.replace(/^\.+/, '')) {
        return `A cookie needs a ${part}`;
    }
    if (part === 'domain') {
        return /[/:;# ]/.test(text) ? 'A host name, without http:// or a port: api.example.com' : undefined;
    }
    return /[=; ]/.test(text) ? "A cookie's name can't contain =, ; or a space" : undefined;
}
