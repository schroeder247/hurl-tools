import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { readSettingsJson } from './projectEdit';

/** What the extension reads from a project's `.hurl/settings.json`. */
export interface ProjectSettings {
    profiles: string[];
    /** Secret names the project needs; their values live in each user's OS keychain. */
    requiredSecrets: string[];
}

const SECRET_NAME = /^[A-Za-z_][A-Za-z0-9_-]*$/;

/** True when `name` can be a Hurl variable and an environment variable suffix. */
export function isValidSecretName(name: string): boolean {
    return SECRET_NAME.test(name);
}

/** Parses settings JSON text; invalid or missing parts give empty lists. */
export function parseSettings(text: string): ProjectSettings {
    try {
        const json = readSettingsJson(text) as { auth?: unknown; profiles?: Record<string, unknown>; variables?: { requiredSecrets?: unknown } };
        const required = Array.isArray(json.variables?.requiredSecrets) ? [...json.variables!.requiredSecrets] : [];
        // Auth values read from secrets (`{ "secret": "name" }`) are needed too, though often
        // not listed: a fresh clone should ask for them before the first run fails.
        authSecretRefs(json.auth, required);
        for (const p of Object.values(json.profiles ?? {})) {
            authSecretRefs((p as { auth?: unknown } | null)?.auth, required);
        }
        return {
            profiles: Object.keys(json.profiles ?? {}),
            requiredSecrets: [...new Set(required.filter((n): n is string => typeof n === 'string' && isValidSecretName(n)))]
        };
    } catch {
        return { profiles: [], requiredSecrets: [] };
    }
}

/** Adds to `out` the secret names that `auth` reads with `{ "secret": "name" }`. */
function authSecretRefs(auth: unknown, out: unknown[]): void {
    if (!auth || typeof auth !== 'object') {
        return;
    }
    for (const v of Object.values(auth as Record<string, unknown>)) {
        if (v && typeof v === 'object' && !Array.isArray(v)) {
            const keys = Object.keys(v);
            const name = (v as { secret?: unknown }).secret;
            if (keys.length === 1 && typeof name === 'string') {
                out.push(name);
            } else {
                authSecretRefs(v, out);
            }
        }
    }
}

/** Reads `.hurl/settings.json` (or the older `hurl.settings.json`) under `root`. */
export function readSettings(root: string): ProjectSettings {
    // Profiles and required secrets of the levels above count too.
    const own = levelSettings(root);
    const merged: ProjectSettings = { profiles: [], requiredSecrets: [] };
    for (const s of [...inheritedLevels(root).map(levelSettings), own]) {
        merged.profiles.push(...s.profiles.filter((p) => !merged.profiles.includes(p)));
        merged.requiredSecrets.push(...s.requiredSecrets.filter((n) => !merged.requiredSecrets.includes(n)));
    }
    return merged;
}

function levelSettings(root: string): ProjectSettings {
    for (const candidate of [path.join(root, '.hurl', 'settings.json'), path.join(root, 'hurl.settings.json')]) {
        try {
            return parseSettings(fs.readFileSync(candidate, 'utf8'));
        } catch {
            // Missing: try the next location.
        }
    }
    return { profiles: [], requiredSecrets: [] };
}

/** Environment that passes secrets to Hurl, which redacts their values in all output. */
export function secretEnv(secrets: Record<string, string>): Record<string, string> {
    const env: Record<string, string> = {};
    for (const [name, value] of Object.entries(secrets)) {
        if (isValidSecretName(name)) {
            env[`HURL_SECRET_${name}`] = value;
        }
    }
    return env;
}

/** Required secrets that have no stored value. */
export function missingSecrets(required: string[], stored: Record<string, string>): string[] {
    return required.filter((n) => !(n in stored));
}

/** Secrets a run gets from the environment VS Code started in (`HURL_SECRET_name`), by name. */
export function environmentSecrets(env: NodeJS.ProcessEnv = process.env): Record<string, string> {
    return Object.fromEntries(Object.entries(env).flatMap(([k, v]) => (k.startsWith('HURL_SECRET_') && v ? [[k.slice('HURL_SECRET_'.length), v]] : [])));
}

/** Where to create a project: the folder itself, or a subfolder inside an existing repo. */
export function projectLocation(folder: string, subfolder: string | undefined): string {
    const sub = (subfolder ?? '').trim().replace(/^[\\/]+|[\\/]+$/g, '');
    return sub ? path.join(folder, sub) : folder;
}

/** `.hurl/jsconfig.json`: turns on type checking for hooks and includes the generated types. */
export const JSCONFIG = JSON.stringify({
    compilerOptions: {
        checkJs: true,
        module: 'ESNext',
        target: 'ES2022',
        lib: ['ES2022'],
        types: [],
        strict: false,
        // Each script is its own module, so plain scripts can reuse names.
        moduleDetection: 'force'
    },
    include: ['scripts/**/*.js', 'types/**/*.d.ts']
}, null, 2) + '\n';

/** A jsconfig.json this extension wrote before plain scripts, which is safe to replace. */
export function isOldJsconfig(text: string): boolean {
    try {
        const old = JSON.parse(JSCONFIG);
        delete old.compilerOptions.moduleDetection;
        return JSON.stringify(JSON.parse(text)) === JSON.stringify(old);
    } catch {
        return false;
    }
}

/** The TypeScript type of a variable's value as hooks see it. */
function tsType(value: unknown): string {
    if (typeof value === 'number') {
        return 'number';
    }
    if (typeof value === 'boolean') {
        return 'boolean';
    }
    if (typeof value === 'string' && /^-?\d+(\.\d+)?$/.test(value)) {
        return 'string | number';
    }
    return 'string';
}

/** The TypeScript type of a JSON value, for typed `steps.<name>.response.json()`. */
export function jsonType(value: unknown, depth = 0): string {
    if (value === null) {
        return 'null';
    }
    if (Array.isArray(value)) {
        if (!value.length || depth > 6) {
            return 'unknown[]';
        }
        const items = [...new Set(value.slice(0, 20).map((v) => jsonType(v, depth + 1)))];
        return items.length === 1 ? `${items[0]}[]` : `(${items.join(' | ')})[]`;
    }
    if (typeof value === 'object') {
        if (depth > 6) {
            return 'Record<string, unknown>';
        }
        const fields = Object.entries(value as Record<string, unknown>).map(
            ([k, v]) => `${/^[A-Za-z_$][\w$]*$/.test(k) ? k : JSON.stringify(k)}: ${jsonType(v, depth + 1)}`
        );
        return fields.length ? `{ ${fields.join('; ')} }` : 'Record<string, unknown>';
    }
    if (typeof value === 'number' || typeof value === 'boolean' || typeof value === 'string') {
        return typeof value;
    }
    return 'unknown';
}

/** A named request's response body as cached: what `steps.<name>` is typed from. */
export interface NamedStepBody {
    name: string;
    body: unknown;
    /** The request's file, relative to the project. */
    file?: string;
}

/** `.hurl/types/project.d.ts`: the project's variable and secret names for hook completion. */
export function projectTypes(vars: Record<string, unknown>, secrets: string[], steps: NamedStepBody[] = [], workspaceVars: Record<string, unknown> = {}): string {
    const quote = (s: string) => JSON.stringify(s);
    const names = Object.keys(vars).sort();
    const lines = [
        '// Generated by the Hurl extension from .hurl/ env files, settings and captured values.',
        '// It is rewritten after runs, so do not edit it.',
        '',
        'interface HurlProjectVariables {',
        ...names.map((n) => `    ${quote(n)}: ${tsType(vars[n])};`),
        '}',
        '',
        '/** What the project inherits from the levels above it. */',
        'interface HurlWorkspaceVariables {',
        ...Object.keys(workspaceVars).sort().map((n) => `    ${quote(n)}: ${tsType(workspaceVars[n])};`),
        '}',
        '',
        `type HurlProjectSecretName = ${secrets.length ? [...secrets].sort().map(quote).join(' | ') : 'string'};`,
        '',
        '/** Requests with a `# @name`, typed from their last cached JSON response. */',
        'interface HurlProjectSteps {',
        ...stepLines(steps),
        '}',
        '',
        '/** The same by file, for `steps.from(file)`. */',
        'interface HurlProjectFiles {',
        ...fileLines(steps),
        '}',
        ''
    ];
    return lines.join('\n');
}

/** Named requests' cached JSON bodies, from every file's `.hurl/cache/` results. */
export function collectSteps(root: string): NamedStepBody[] {
    const out: NamedStepBody[] = [];
    const cacheDir = path.join(root, '.hurl', 'cache');
    const walk = (dir: string): void => {
        let names: fs.Dirent[];
        try {
            names = fs.readdirSync(dir, { withFileTypes: true });
        } catch {
            return;
        }
        for (const d of names) {
            const full = path.join(dir, d.name);
            if (d.isDirectory()) {
                walk(full);
            } else if (d.name.endsWith('.json')) {
                try {
                    const cache = JSON.parse(fs.readFileSync(full, 'utf8')) as {
                        entries?: { name?: string; response?: { body?: unknown } }[];
                    };
                    const file = path.relative(cacheDir, full).replace(/\\/g, '/').replace(/\.json$/, '');
                    for (const e of cache.entries ?? []) {
                        if (e.name) {
                            const body = e.response?.body;
                            out.push({ name: e.name, body: body !== null && typeof body === 'object' ? body : undefined, file });
                        }
                    }
                } catch {
                    // Not a results file.
                }
            }
        }
    };
    walk(cacheDir);
    return out;
}

function stepLines(steps: NamedStepBody[]): string[] {
    const byName = new Map<string, Set<string>>();
    for (const s of steps) {
        const types = byName.get(s.name) ?? new Set<string>();
        types.add(s.body === undefined ? 'any' : jsonType(s.body));
        byName.set(s.name, types);
    }
    return [...byName.keys()].sort().map((name) => {
        const types = [...byName.get(name)!];
        const body = types.includes('any') ? 'any' : types.join(' | ');
        return `    ${JSON.stringify(name)}: HurlStep<${body}>;`;
    });
}

function fileLines(steps: NamedStepBody[]): string[] {
    const files = [...new Set(steps.flatMap((s) => (s.file ? [s.file] : [])))].sort();
    return files.map((file) => {
        const own = stepLines(steps.filter((s) => s.file === file)).map((l) => l.trim());
        return `    ${JSON.stringify(file)}: { ${own.join(' ')} };`;
    });
}

/** Parses dotenv text into name/value pairs (quotes removed). */
export function parseDotenv(text: string): Record<string, string> {
    const out: Record<string, string> = {};
    for (const raw of text.split(/\r?\n/)) {
        // `export NAME=value` is the same variable, as runs read it.
        const line = raw.trim().replace(/^export\s+/, '');
        const eq = line.indexOf('=');
        if (!line || line.startsWith('#') || eq < 1) {
            continue;
        }
        let value = line.slice(eq + 1).trim();
        if (/^(['"]).*\1$/.test(value)) {
            value = value.slice(1, -1);
        }
        out[line.slice(0, eq).trim()] = value;
    }
    return out;
}

/** The phases a `# @<phase> script.js` comment can bind. */
export type HookPhase = 'before' | 'after' | 'onError';

/**
 * Template for a new script: plain code that runs top to bottom, with `request`,
 * `response`, `vars`, `test` and the rest already in scope.
 */
export function hookTemplate(phase: HookPhase): string {
    if (phase === 'onError') {
        return [
            '// Runs when the request fails. Call retry(), skip() or abort(); doing nothing goes on with the run.',
            'if (event.status === 503 && event.canRetry) retry();',
            ''
        ].join('\n');
    }
    return phase === 'before'
        ? [
            '// Runs before the request is sent. Values set with vars.set() fill {{name}} in the request.',
            'vars.set("timestamp", Date.now());',
            ''
        ].join('\n')
        : [
            '// Runs after the response arrives. Check it with test() and expect(), keep values with vars.set().',
            'test("responds with 2xx", () => expect(response.status).toBeLessThan(300));',
            ''
        ].join('\n');
}

/**
 * When a script is meant to run: from what a module script exports, else from the name
 * Add Script Hook gives it (`x.after.js`), else from what a plain script reads (`event`
 * or `retry()` for onError, `response` for after). Undefined when nothing says.
 */
export function scriptPhase(text: string, fileName: string): HookPhase | undefined {
    const exported = (p: string) => new RegExp(`^\\s*export\\s+(async\\s+)?function\\s*\\*?\\s*${p}\\b`, 'm').test(text);
    const exports = (['before', 'after', 'onError'] as const).filter(exported);
    if (exports.length === 1) {
        return exports[0];
    }
    if (exports.length > 1) {
        return exports.includes('before') ? 'before' : exports[0];
    }
    const named = /\.(before|after|onError)\.m?js$/i.exec(fileName)?.[1];
    if (named) {
        return (['before', 'after', 'onError'] as const).find((p) => p.toLowerCase() === named.toLowerCase());
    }
    if (/^\s*export\b/m.test(text)) {
        return undefined;
    }
    const code = text.replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, '');
    if (/\b(event\s*\.|retry\s*\(|abort\s*\()/.test(code)) {
        return 'onError';
    }
    if (/\bresponse\b/.test(code)) {
        return 'after';
    }
    return undefined;
}

/** A hook export with no JSDoc type, so its context (`steps`, `vars`, ...) is `any`. */
export interface UntypedHook {
    /** 0-based line of the `export function` declaration. */
    line: number;
    phase: HookPhase;
    /** Leading whitespace of the declaration, for the inserted comment. */
    indent: string;
}

/** Finds `export function before/after` declarations without a `@param {Hurl...Context}`. */
export function untypedHooks(text: string): UntypedHook[] {
    const lines = text.split(/\r?\n/);
    const out: UntypedHook[] = [];
    lines.forEach((l, i) => {
        const m = /^(\s*)export\s+(?:async\s+)?function\s*\*?\s*(before|after|onError)\s*\(/.exec(l);
        if (!m) {
            return;
        }
        // The JSDoc block (if any) right above the declaration.
        let j = i - 1;
        let doc = '';
        while (j >= 0 && /^\s*(\/\*\*|\*|\*\/)/.test(lines[j]) ) {
            doc = lines[j] + '\n' + doc;
            j--;
        }
        if (!/@param\s*\{\s*Hurl(Before|After|Error)?Context\s*\}/.test(doc) && !/@type\s*\{/.test(doc)) {
            out.push({ line: i, phase: m[2] as HookPhase, indent: m[1] });
        }
    });
    return out;
}

/** The JSDoc line that types a hook's context. */
export function hookTypeComment(phase: HookPhase): string {
    const type = { before: 'HurlBeforeContext', after: 'HurlAfterContext', onError: 'HurlErrorContext' }[phase];
    return `/** @param {${type}} ctx */`;
}

/** Proxy settings that VS Code users configure once (`http.proxy`, `http.noProxy`). */
export interface ProxySettings {
    proxy?: string;
    noProxy?: string[];
}

/**
 * Environment that makes Hurl (libcurl) use VS Code's proxy. Variables already set in
 * the environment win, so a proxy configured for the whole machine is not overridden.
 */
export function proxyEnvFrom(settings: ProxySettings, env: NodeJS.ProcessEnv): Record<string, string> {
    const out: Record<string, string> = {};
    const has = (name: string) => Boolean(env[name] || env[name.toLowerCase()]);
    const proxy = settings.proxy?.trim();
    if (proxy && !has('HTTPS_PROXY') && !has('HTTP_PROXY') && !has('ALL_PROXY')) {
        out.HTTPS_PROXY = proxy;
        out.HTTP_PROXY = proxy;
        // libcurl reads only the lowercase http_proxy, for security reasons.
        out.http_proxy = proxy;
    }
    const noProxy = (settings.noProxy ?? []).map((h) => h.trim()).filter(Boolean);
    if (noProxy.length && !has('NO_PROXY')) {
        out.NO_PROXY = noProxy.join(',');
    }
    return out;
}

/**
 * Default base name for a new hook script: the request's `# @name`, else the file name and
 * the request's number (`orders-2`). Never a URL segment, which may hold an id or a secret.
 */
export function hookScriptBase(text: string, entry: { index: number; line: number }, fileBase: string): string {
    const lines = text.split(/\r?\n/);
    for (let i = entry.line - 1; i >= 0 && lines[i].trim().startsWith('#'); i--) {
        const m = /^\s*#\s*@name\s+(\S+)/.exec(lines[i]);
        if (m) {
            return m[1].replace(/[^A-Za-z0-9_-]/g, '-');
        }
    }
    return `${fileBase.replace(/[^A-Za-z0-9_-]/g, '-') || 'request'}-${entry.index}`;
}

/**
 * The `.hurl/` levels above project `root` that it inherits from, the workspace first:
 * up to the repository root (`.git`), the home folder, or a level whose settings say
 * `"inherit": false`. Empty when `root` itself says so.
 */
export function inheritedLevels(root: string): string[] {
    const standalone = (dir: string): boolean => {
        try {
            return (readSettingsJson(fs.readFileSync(path.join(dir, '.hurl', 'settings.json'), 'utf8')) as { inherit?: unknown }).inherit === false;
        } catch {
            return false;
        }
    };
    const out: string[] = [];
    if (standalone(root) || fs.existsSync(path.join(root, '.git'))) {
        return out;
    }
    const home = os.homedir();
    let dir = path.dirname(root);
    while (dir !== path.dirname(dir) && dir !== home) {
        if (fs.existsSync(path.join(dir, '.hurl'))) {
            out.push(dir);
            if (standalone(dir)) {
                break;
            }
        }
        if (fs.existsSync(path.join(dir, '.git'))) {
            break;
        }
        dir = path.dirname(dir);
    }
    return out.reverse();
}

/** How many values a `.hurl/` level defines itself: its `.env` and its settings' inline variables. */
export function levelValueCount(dir: string): number {
    return levelValueNames(dir).size;
}

/** The names a `.hurl/` level defines itself: its `.env` and its settings' inline variables. */
export function levelValueNames(dir: string): Set<string> {
    const names = new Set<string>();
    try {
        Object.keys(parseDotenv(fs.readFileSync(path.join(dir, '.hurl', '.env'), 'utf8'))).forEach((n) => names.add(n));
    } catch {
        // No .env.
    }
    try {
        const json = readSettingsJson(fs.readFileSync(path.join(dir, '.hurl', 'settings.json'), 'utf8')) as { variables?: { inline?: Record<string, unknown> } };
        Object.keys(json.variables?.inline ?? {}).forEach((n) => names.add(n));
    } catch {
        // No settings.
    }
    return names;
}

/** A first request for a new file: `GET {{host}}` when the project (or a level it inherits) defines a base URL variable. */
export function newRequestTemplate(root: string): string {
    const names = new Set<string>();
    for (const dir of [...inheritedLevels(root), root]) {
        levelValueNames(dir).forEach((n) => names.add(n));
    }
    const base = ['host', 'HOST', 'base', 'base_url', 'baseUrl', 'BASE_URL'].find((n) => names.has(n));
    return base ? `GET {{${base}}}\nHTTP 200\n` : 'GET https://example.org\nHTTP 200\n';
}

/**
 * What Paste cURL as Hurl fits a request to: the base URL variables of the project and the
 * levels it inherits (`.env`, then settings' inline variables, nearest level last so it
 * wins), and whether its settings follow redirects.
 */
export function curlImportContext(root: string): { urls: Record<string, string>; followsRedirects: boolean } {
    const urls: Record<string, string> = {};
    // Off unless set, as in Hurl. `locationTrusted` follows them too.
    let location = false;
    let locationTrusted = false;
    for (const dir of [...inheritedLevels(root), root]) {
        try {
            Object.assign(urls, parseDotenv(fs.readFileSync(path.join(dir, '.hurl', '.env'), 'utf8')));
        } catch {
            // No .env.
        }
        try {
            const json = readSettingsJson(fs.readFileSync(path.join(dir, '.hurl', 'settings.json'), 'utf8')) as { variables?: { inline?: Record<string, unknown> }; http?: { location?: unknown; locationTrusted?: unknown; location_trusted?: unknown } };
            for (const [name, value] of Object.entries(json.variables?.inline ?? {})) {
                if (typeof value === 'string') {
                    urls[name] = value;
                }
            }
            if (typeof json.http?.location === 'boolean') {
                location = json.http.location;
            }
            const trusted = json.http?.locationTrusted ?? json.http?.location_trusted;
            if (typeof trusted === 'boolean') {
                locationTrusted = trusted;
            }
        } catch {
            // No settings.
        }
    }
    for (const name of Object.keys(urls)) {
        if (!/^https?:\/\//.test(urls[name].trim())) {
            delete urls[name];
        }
    }
    return { urls, followsRedirects: location || locationTrusted };
}

/** The profiles of the project at `root` and the levels it inherits, as settings define them (nearest wins). */
export function profileDefinitions(root: string): Record<string, unknown> {
    const out: Record<string, unknown> = {};
    for (const dir of [...inheritedLevels(root), root]) {
        try {
            const json = readSettingsJson(fs.readFileSync(path.join(dir, '.hurl', 'settings.json'), 'utf8')) as { profiles?: Record<string, unknown> };
            Object.assign(out, json.profiles ?? {});
        } catch {
            // No settings.
        }
    }
    return out;
}

/**
 * What a profile changes, in a line: its variables (a URL with its value, as `host →
 * http://localhost:3000`, other values by name only, as they may be private) and the other
 * settings it sets (`insecure`, `http.proxy`).
 */
export function profileSummary(profile: unknown): string {
    if (!profile || typeof profile !== 'object') {
        return '';
    }
    const parts: string[] = [];
    const settings = profile as Record<string, unknown>;
    const vars = settings.variables && typeof settings.variables === 'object' ? settings.variables as Record<string, unknown> : {};
    for (const [name, value] of Object.entries(vars)) {
        parts.push(typeof value === 'string' && /^https?:\/\//.test(value) ? `${name} → ${value}` : name);
    }
    const walk = (obj: Record<string, unknown>, prefix: string) => {
        for (const [key, value] of Object.entries(obj)) {
            if (!prefix && key === 'variables') {
                continue;
            }
            if (value && typeof value === 'object' && !Array.isArray(value)) {
                walk(value as Record<string, unknown>, `${prefix}${key}.`);
            } else {
                parts.push(value === true ? `${prefix}${key}` : value === false ? `no ${prefix}${key}` : `${prefix}${key}`);
            }
        }
    };
    walk(settings, '');
    return parts.join(', ');
}

/**
 * What a run with `profile` leaves for later ones is in files of its own, so a login of one
 * environment never reaches another. The names are hurl-script's `profile_files.rs`.
 */
function profileSuffix(profile?: string): string {
    const name = [...Buffer.from(profile ?? '')]
        .map((b) => (/[\w.-]/.test(String.fromCharCode(b)) ? String.fromCharCode(b) : `%${b.toString(16).toUpperCase().padStart(2, '0')}`))
        .join('');
    return name && `.${name}`;
}

/** The file in `.hurl/` with the values that runs with `profile` captured. */
export function captureFile(profile?: string): string {
    return `.env.cache${profileSuffix(profile)}`;
}

/** The cookie jar of runs with `profile`, in `.hurl/cache/`. */
export function cookieJarFile(profile?: string): string {
    return `cookies${profileSuffix(profile)}.txt`;
}

/** The files in `.hurl/` that belong to runs with `profile`. */
export function profileFiles(profile: string): string[] {
    const jar = cookieJarFile(profile);
    return [captureFile(profile), `cache/${jar}`, `cache/${jar.replace(/txt$/, 'origins')}`];
}

/** The profile whose captures `file` holds: '' for runs without one, undefined for another kind of file. */
export function capturesOf(file: string): string | undefined {
    const m = /^\.env\.cache(?:\.(.+))?$/.exec(file);
    if (!m) {
        return undefined;
    }
    try {
        return decodeURIComponent(m[1] ?? '');
    } catch {
        return m[1];
    }
}
