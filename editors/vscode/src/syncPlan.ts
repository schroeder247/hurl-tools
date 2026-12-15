/**
 * The plan `hurl-tools sync --dry-run --json` prints, and what the editor makes of it:
 * which files to write, what to report in Problems, and the settings.json edit that adds
 * a source. Pure, so it is unit tested without VS Code.
 */
import { applyEdits, findNodeAtLocation, modify, parseTree } from 'jsonc-parser';

export type SyncAction = 'create' | 'update' | 'unchanged' | 'edited' | 'conflict' | 'removed' | 'deleted' | 'write' | 'delete';

export interface SyncChange {
    /** Relative to the project root, with `/`. */
    path: string;
    action: SyncAction;
    source?: string;
    operation?: string;
    /** New content, for create, update, write and (for review) conflict. */
    content?: string;
}

export interface SyncPlan {
    version: number;
    root: string;
    changes: SyncChange[];
    errors: string[];
    /** Things to look at that don't stop a sync (no usable server, plain http). */
    warnings?: string[];
    /** Each synced source: its server, the host variable its requests use, the auth variables they need. */
    sources?: { name: string; title?: string; server?: string | null; hostVariable?: string; authVariables?: string[] }[];
}

export interface SyncSource {
    name: string;
    from?: string;
    command?: string;
    output?: string;
    hostVariable?: string;
}

/** Parses the CLI's JSON output; throws with the output's first line when it is not a plan. */
export function parsePlan(stdout: string): SyncPlan {
    const text = stdout.trim();
    try {
        const plan = JSON.parse(text) as SyncPlan;
        if (Array.isArray(plan.changes)) {
            return { ...plan, errors: plan.errors ?? [] };
        }
    } catch {
        // fall through
    }
    throw new Error(text.split('\n')[0] || 'hurl-tools sync printed nothing');
}

/** True for a source that is a plain file: checked in the background without network or shell. */
export function isLocal(source: SyncSource): boolean {
    return !source.command && !!source.from && !/^https?:\/\//i.test(source.from);
}

/** The changes a sync writes, in the order a preview lists them. */
export function writes(plan: SyncPlan): SyncChange[] {
    const order: SyncAction[] = ['create', 'update', 'write', 'delete'];
    return plan.changes
        .filter((c) => order.includes(c.action))
        .sort((a, b) => order.indexOf(a.action) - order.indexOf(b.action) || a.path.localeCompare(b.path));
}

/** Requests only (not the index, lock or schemas). */
const requests = (plan: SyncPlan, action: SyncAction) => plan.changes.filter((c) => c.action === action && c.operation).length;

/** One line for a notification or the status bar: "3 new, 1 updated, 2 to review". */
export function summary(plan: SyncPlan): string {
    const parts: string[] = [];
    const add = (n: number, what: string) => n && parts.push(`${n} ${what}`);
    add(requests(plan, 'create'), 'new');
    add(requests(plan, 'update'), 'updated');
    add(requests(plan, 'conflict'), 'to review');
    add(requests(plan, 'removed'), 'removed upstream');
    if (!parts.length) {
        parts.push(plan.errors.length ? 'nothing synced' : 'up to date');
    }
    return parts.join(', ');
}

/** True when the plan would change requests, schemas or the index. */
export function hasWrites(plan: SyncPlan): boolean {
    return writes(plan).some((c) => c.path !== '.hurl/sync.lock');
}

/** A label for a change in the refactor preview, so related files group together. */
export function changeLabel(c: SyncChange): string {
    switch (c.action) {
        case 'create':
            return 'New requests';
        case 'update':
            return 'Updated requests (no local edits)';
        case 'delete':
            return 'Schemas no longer used';
        default:
            return 'Operation index, schemas and lock';
    }
}

/** What Problems says about one file of a plan; undefined when there is nothing to say. */
export interface Finding {
    path: string;
    kind: 'conflict' | 'removed';
    source: string;
    operation: string;
    message: string;
    /** The upstream version, for "Take Upstream Version" and Compare. */
    upstream?: string;
}

export function findings(plan: SyncPlan): Finding[] {
    return plan.changes.flatMap((c): Finding[] => {
        if (!c.source || !c.operation) {
            return [];
        }
        if (c.action === 'conflict') {
            return [{
                path: c.path, kind: 'conflict', source: c.source, operation: c.operation, upstream: c.content,
                message: `${c.operation} changed in the "${c.source}" API description since you edited this request.`
            }];
        }
        if (c.action === 'removed') {
            return [{
                path: c.path, kind: 'removed', source: c.source, operation: c.operation,
                message: `${c.operation} is no longer in the "${c.source}" API description.`
            }];
        }
        return [];
    });
}

/** Per source: how many requests a sync would create or update, for a hint on settings.json. */
export function pendingBySource(plan: SyncPlan): Map<string, { create: number; update: number }> {
    const out = new Map<string, { create: number; update: number }>();
    for (const c of plan.changes) {
        if (c.source && c.operation && (c.action === 'create' || c.action === 'update')) {
            const n = out.get(c.source) ?? { create: 0, update: 0 };
            n[c.action]++;
            out.set(c.source, n);
        }
    }
    return out;
}

/** The source names an error belongs to ("petstore: Could not read ..."). */
export function errorSource(error: string): string | undefined {
    return /^([A-Za-z0-9_-]+): /.exec(error)?.[1];
}

/** The sources under "sync.sources" in settings.json text (JSONC). */
export function readSources(settingsText: string): SyncSource[] {
    const tree = parseTree(settingsText || '{}');
    const node = tree && findNodeAtLocation(tree, ['sync', 'sources']);
    if (!node || node.type !== 'array') {
        return [];
    }
    return (node.children ?? []).flatMap((n) => {
        const name = n.type === 'object' && findNodeAtLocation(n, ['name'])?.value;
        if (typeof name !== 'string') {
            return [];
        }
        const get = (k: string) => {
            const v = findNodeAtLocation(n, [k])?.value;
            return typeof v === 'string' ? v : undefined;
        };
        return [{ name, from: get('from'), command: get('command'), output: get('output'), hostVariable: get('hostVariable') }];
    });
}

/** Offset and length of a source's entry in settings.json, for a diagnostic. */
export function sourceSpan(settingsText: string, name: string): { offset: number; length: number } | undefined {
    const tree = parseTree(settingsText || '{}');
    const list = tree && findNodeAtLocation(tree, ['sync', 'sources']);
    const entry = list?.children?.find((n) => findNodeAtLocation(n, ['name'])?.value === name);
    const at = entry && findNodeAtLocation(entry, ['name']);
    return at ? { offset: at.offset, length: at.length } : undefined;
}

/** settings.json with `source` added to (or replacing the same name in) "sync.sources". */
export function withSource(settingsText: string, source: SyncSource): string {
    const text = settingsText.trim() ? settingsText : '{}\n';
    const existing = readSources(text);
    const i = existing.findIndex((s) => s.name === source.name);
    const value = Object.fromEntries(Object.entries(source).filter(([, v]) => v !== undefined));
    const opts = { formattingOptions: { insertSpaces: true, tabSize: detectIndent(text), eol: text.includes('\r\n') ? '\r\n' : '\n' } };
    const where = i >= 0 ? ['sync', 'sources', i] : ['sync', 'sources', existing.length];
    const edits = existing.length || i >= 0
        ? modify(text, where, value, { ...opts, isArrayInsertion: i < 0 })
        : modify(text, ['sync', 'sources'], [value], opts);
    return applyEdits(text, edits);
}

function detectIndent(text: string): number {
    const m = /\n( +)"/.exec(text);
    return m ? m[1].length : 4;
}

const GENERIC = new Set(['openapi-spec', 'api-docs', 'apidocs', 'api', 'apis', 'doc', 'docs', 'latest', 'master', 'main', 'raw', 'www',
    'githubusercontent', 'operation', 'description', 'descriptions', 'public', 'static', 'assets', 'refs', 'heads', 'json', 'yaml', 'com',
    'org', 'io', 'net', 'dev', 'co', 'app', 'gist', 'cdn', 'jsdelivr', 'gh', 'unpkg', 'schema', 'schemas', 'definition', 'definitions']);
const generic = (part: string) => {
    const p = part.toLowerCase();
    return !p || GENERIC.has(p) || /^(v|spec|specs|openapi|swagger)[\d.-]*$/.test(p);
};
const slug = (part: string) => part.replace(/\./g, '-').replace(/[^A-Za-z0-9_-]/g, '-').replace(/^-+|-+$/g, '');

/**
 * A source name from a file name or URL, as `hurl-tools sync` derives it: `petstore` for
 * `.../petstore.yaml`. Generic parts (`openapi.json`, `v3`, `api`, `master`, a file host)
 * are skipped: `https://petstore3.swagger.io/api/v3/openapi.json` gives `petstore3`.
 */
export function nameFrom(from: string): string {
    const url = from.split(/[?#]/)[0];
    const m = /^[a-z][a-z0-9+.-]*:\/\/([^/]*)(.*)$/i.exec(url);
    const host = m ? m[1].split(':')[0] : '';
    const parts = (m ? m[2] : url).split(/[/\\]/).filter(Boolean);
    if (parts.length) {
        parts[parts.length - 1] = parts[parts.length - 1].replace(/\.(json|ya?ml)$/i, '');
    }
    const candidates = [...parts.reverse(), ...host.split('.')];
    const found = candidates.find((c) => !generic(c) && !generic(slug(c)));
    return found ? slug(found) : 'api';
}

/** Valid as a source name (it becomes a folder and a file prefix). */
export function isValidSourceName(name: string): boolean {
    return /^[A-Za-z0-9_-]+$/.test(name);
}

/** Looks like an OpenAPI or Swagger description (from its first few KB). */
export function looksLikeSpec(head: string): boolean {
    return /["']?(openapi|swagger)["']?\s*:\s*["']?[23]\./.test(head);
}

/** The base URL for `{{host}}` from operations.json's sources. */
export function serverFor(operationsText: string, source: string): { server: string; variable: string } | undefined {
    try {
        const doc = JSON.parse(operationsText) as { sources?: { name: string; server?: string | null; hostVariable?: string }[] };
        const s = doc.sources?.find((x) => x.name === source);
        return s?.server ? { server: s.server, variable: s.hostVariable || 'host' } : undefined;
    } catch {
        return undefined;
    }
}
