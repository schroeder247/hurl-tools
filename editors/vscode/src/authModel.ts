import { edit, readSettingsJson } from './projectEdit';

/**
 * Auth from `.hurl/settings.json` ("auth"), as `hurl-tools auth` reports it. The binary
 * owns tokens: it gets, caches and refreshes them, and the editor only shows their state
 * and starts sign-ins that need a person (browser or device code). See docs/AUTH.md.
 */
export interface AuthStatus {
    method: string;
    /** none, configured (no token: Basic, API key…), valid, expired, refreshable, signedOut. */
    state: string;
    flow?: string;
    definedIn?: string | null;
    profile?: string | null;
    expiresAt?: number | null;
    obtainedAt?: number;
    scope?: string | null;
    interactive?: boolean;
    hasRefreshToken?: boolean;
    claims?: Record<string, unknown> | null;
    /** Why the status could not be read. */
    error?: string;
}

export const METHOD_LABELS: Record<string, string> = {
    basic: 'Basic',
    bearer: 'Bearer token',
    apiKey: 'API key',
    oauth2: 'OAuth 2',
    jwt: 'JWT',
    awsSigv4: 'AWS SigV4',
    digest: 'Digest',
    ntlm: 'NTLM',
    negotiate: 'Negotiate',
    mtls: 'Client certificate'
};

/** "52m", "3h", "2d": how long until `at` (unix seconds). */
export function timeLeft(at: number, now: number): string {
    const s = Math.max(0, at - now);
    if (s < 60) {
        return `${Math.floor(s)}s`;
    }
    if (s < 3600) {
        return `${Math.floor(s / 60)}m`;
    }
    if (s < 86400) {
        return `${Math.floor(s / 3600)}h`;
    }
    return `${Math.floor(s / 86400)}d`;
}

/** The status bar text, tooltip and whether it needs attention. */
export function describeAuth(s: AuthStatus, now = Date.now() / 1000): { text: string; tooltip: string; warning: boolean } {
    const method = METHOD_LABELS[s.method] ?? s.method;
    if (s.error) {
        return { text: `$(key) ${method}: error`, tooltip: s.error, warning: true };
    }
    const where = s.definedIn ? `\n\nSet in ${s.definedIn}${s.profile ? `, profile ${s.profile}` : ''}.` : '';
    switch (s.state) {
        case 'valid': {
            const left = s.expiresAt ? ` · ${timeLeft(s.expiresAt, now)}` : '';
            const until = s.expiresAt ? `valid until ${new Date(s.expiresAt * 1000).toLocaleString()}` : 'valid';
            return { text: `$(key) ${method}${left}`, tooltip: `${method}${s.flow ? ` (${s.flow})` : ''}: token ${until}.${s.scope ? `\nScopes: ${s.scope}` : ''}${where}`, warning: false };
        }
        case 'refreshable':
            return { text: `$(key) ${method} · refresh`, tooltip: `${method}: the token expired and is refreshed on the next run.${where}`, warning: false };
        case 'expired':
        case 'signedOut': {
            const what = s.state === 'expired' ? 'the token expired' : 'not signed in';
            const next = s.interactive ? 'Click to sign in.' : 'A token is fetched on the next run.';
            return { text: `$(key) ${method} · ${s.interactive ? 'sign in' : s.state === 'expired' ? 'expired' : 'no token'}`, tooltip: `${method}: ${what}. ${next}${where}`, warning: !!s.interactive };
        }
        default:
            return { text: `$(key) ${method}`, tooltip: `${method}, applied to every request.${where}`, warning: false };
    }
}

/** A secret name for a credential of the wizard: `name`, or `name_2` if taken. */
export function freeSecretName(name: string, taken: string[]): string {
    let n = name;
    for (let i = 2; taken.includes(n); i++) {
        n = `${name}_${i}`;
    }
    return n;
}

/** settings.json `text` with `auth` set at the project (or a profile) level. */
export function setAuth(text: string, auth: unknown, profile?: string): string {
    return edit(text, profile ? ['profiles', profile, 'auth'] : ['auth'], auth);
}

/** The names in every `{ "secret": name }` under `value`. */
function secretNames(value: unknown): string[] {
    if (!value || typeof value !== 'object') {
        return [];
    }
    return Object.entries(value).flatMap(([k, v]) => (k === 'secret' && typeof v === 'string' ? [v] : secretNames(v)));
}

/**
 * The secrets that only the "auth" block being replaced uses, so the wizard may store new
 * values under their names. Any other stored secret keeps its value: another profile, the
 * project's own block or a request may read it.
 */
export function replaceableSecrets(text: string, profile?: string): string[] {
    const settings = readSettingsJson(text);
    const holder = profile ? settings.profiles?.[profile] : settings;
    const mine = secretNames(holder?.auth);
    if (holder) {
        delete holder.auth;
    }
    const others = secretNames(settings);
    return mine.filter((n) => !others.includes(n));
}

/** A complete http(s) URL, or one that starts with a `{{variable}}`. */
export function isEndpoint(url: string): boolean {
    return /^(https?:\/\/[^\s/]|\{\{)/.test(url.trim());
}

/**
 * The origin (`http://127.0.0.1:<port>`) of a loopback redirect URI, the address to
 * forward when hurl-tools runs on another machine than the browser. Undefined for other
 * hosts or a URI without a port.
 */
export function loopbackOrigin(redirectUri: string): string | undefined {
    let u: URL;
    try {
        u = new URL(redirectUri);
    } catch {
        return undefined;
    }
    const host = u.hostname.replace(/^\[|\]$/g, '').toLowerCase();
    if (u.protocol !== 'http:' || !u.port || !['127.0.0.1', 'localhost', '::1'].includes(host)) {
        return undefined;
    }
    return `http://${u.host}`;
}
