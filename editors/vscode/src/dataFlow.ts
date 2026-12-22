/**
 * How data moves through one .hurl file: which request (or hook) produces each variable
 * and cookie, which ones read it, and where the inputs from outside the file live. Pure
 * (no `vscode`), so it is unit-tested with plain mocha; the pipeline view draws it.
 */
import { entryLabel, parseEntries } from './model';

/** Where a variable from outside the file is defined. */
export interface VariableSource {
    /** Short label: `secret`, `.env`, `.env.local`, `settings`, `profile dev`, `.env.cache`, `environment`. */
    source: string;
    file?: string;
    /** 0-based line in `file`. */
    line?: number;
    /** 0-based column of the key on that line. */
    character?: number;
    /** Which workspace level defines it: an index into `DataFlow.levels` (0 = outermost). */
    level?: number;
    /** Other levels that define it too and that this definition wins over, or loses to. */
    alsoIn?: string[];
}

/** A folder with a `.hurl/` directory: the workspace levels above a project, then the project. */
export interface FlowLevel {
    dir: string;
    label: string;
    kind: 'workspace' | 'project';
}

export interface FlowHook {
    phase: 'before' | 'after' | 'onError';
    script: string;
    /** 0-based line of the `# @before x.js` comment. */
    line: number;
    /** Variables the script sets with `vars.set("name", ...)`. */
    writes: string[];
    /** Variables it reads with `vars.get("name")`, and steps it reads (`steps.login`). */
    reads: string[];
    /** Files it calls with `hurl.run("login.hurl")`. */
    runs: string[];
    /** Cookies it sets with `cookies.set("name", ...)`. */
    cookies: string[];
    /** Variables it saves to `.env` with `vars.persist("name", ...)`. */
    persists: string[];
}

export interface FlowNode {
    index: number;
    label: string;
    /** 0-based request line. */
    line: number;
    /** Variables the request uses (`{{name}}`). */
    reads: string[];
    /** Variables its `[Captures]` set. */
    captures: string[];
    hooks: FlowHook[];
    /** Cookies it sends: its `[Cookies]` section, and those the last run sent. */
    cookiesSent: string[];
    /** Cookies its responses set (from the last run). */
    cookiesSet: string[];
    /** Captured values from the last run, for tooltips. */
    values: Record<string, string>;
}

export interface FlowInput {
    name: string;
    usedBy: number[];
    where?: VariableSource;
}

export interface FlowEdge {
    from: number;
    to: number;
    variable: string;
    kind: 'capture' | 'hook' | 'cookie';
    /** 0-based line that produces it: the capture, or the hook comment. */
    line?: number;
}

export interface DataFlow {
    nodes: FlowNode[];
    inputs: FlowInput[];
    edges: FlowEdge[];
    /** Workspace levels, outermost first, when known. */
    levels?: FlowLevel[];
    /** Files called with `hurl.run` from this file's hooks. */
    called?: CalledFile[];
}

/** A file a hook runs with `hurl.run`, and who calls it. */
export interface CalledFile {
    /** The path as written in the script. */
    name: string;
    /** Resolved path, when the file exists. */
    file?: string;
    /** The project it belongs to, when that is not the caller's. */
    project?: string;
    steps: { index: number; label: string; line: number; captures: string[] }[];
    /** What its requests capture: the calling hook gets them back. */
    captures: string[];
    callers: { entry: number; phase: FlowHook['phase']; script: string; loop: boolean; scriptFile?: string; scriptLine?: number; writes: string[] }[];
}

/** What a run of the file left behind, per 1-based request line. */
export interface FlowResult {
    calls: { request: { headers: { name: string; value: string }[]; cookies?: { name: string }[] }; response: { headers: { name: string; value: string }[] } }[];
    captures: { name: string; value: unknown }[];
}

const HOOK = /^\s*#\s*@(before|after|onError)\s+(\S+)/;
const SECTION = /^\s*\[([A-Za-z]+)\]\s*(#.*)?$/;
/** A variable that a request's [Options] set, for it and the requests after it. */
const VARIABLE_OPTION = /^\s*variable\s*:\s*([A-Za-z_][\w-]*)\s*=/;
const KEY = /^\s*([A-Za-z_][\w.-]*)\s*:/;

/** Variables a hook script sets and reads, and the files it runs with `hurl.run`. */
export function scriptUse(text: string): { writes: string[]; reads: string[]; runs: string[]; cookies: string[]; persists: string[] } {
    const all = (...res: RegExp[]) => [...new Set(res.flatMap((re) => [...text.matchAll(re)].map((m) => m[1])))];
    const writes = all(
        /\bvars\.(?:set|persist)\(\s*["'`]([\w.-]+)["'`]/g,
        /\bvariables\.([A-Za-z_]\w*)\s*=(?!=)/g,
        /\bvariables\[\s*["'`]([\w.-]+)["'`]\s*\]\s*=(?!=)/g
    );
    const reads = all(
        /\bvars\.get\(\s*["'`]([\w.-]+)["'`]/g,
        /\bvariables\.([A-Za-z_]\w*)\b(?!\s*=(?!=))/g,
        /\bvariables\[\s*["'`]([\w.-]+)["'`]\s*\](?!\s*=(?!=))/g
    );
    return {
        writes,
        reads: [...reads, ...all(/\bsteps\.([A-Za-z_]\w*)/g).map((s) => `steps.${s}`)],
        runs: all(/\bhurl\.run\(\s*["'`]([^"'`]+)["'`]/g),
        cookies: all(/\bcookies\.set\(\s*["'`]([^"'`;=\s]+)["'`]/g),
        persists: all(/\bvars\.persist\(\s*["'`]([\w.-]+)["'`]/g)
    };
}

function cookieNames(header: string): string[] {
    return header.split(';').map((p) => p.split('=')[0].trim()).filter(Boolean);
}

export function buildDataFlow(
    text: string,
    script: (name: string) => string | undefined = () => undefined,
    where: (variable: string) => VariableSource | undefined = () => undefined,
    result: (line1: number) => FlowResult | undefined = () => undefined
): DataFlow {
    const lines = text.split(/\r?\n/);
    const entries = parseEntries(text);
    const nodes: FlowNode[] = [];
    const edges: FlowEdge[] = [];
    const inputs = new Map<string, number[]>();
    const producer = new Map<string, { entry: number; kind: 'capture' | 'hook'; line: number }>();
    const cookieSetter = new Map<string, number>();

    const use = (entry: number, v: string) => {
        const p = producer.get(v);
        if (p && p.entry !== entry) {
            if (!edges.some((e) => e.from === p.entry && e.to === entry && e.variable === v)) {
                edges.push({ from: p.entry, to: entry, variable: v, kind: p.kind, line: p.line });
            }
        } else if (!p) {
            const users = inputs.get(v) ?? [];
            if (!users.includes(entry)) {
                users.push(entry);
            }
            inputs.set(v, users);
        }
    };

    for (const e of entries) {
        // Hook comments right above the request line.
        const hooks: FlowHook[] = [];
        for (let i = e.line - 1; i >= 0 && /^\s*#/.test(lines[i]); i--) {
            const m = HOOK.exec(lines[i]);
            if (m) {
                hooks.unshift({ phase: m[1] as FlowHook['phase'], script: m[2], line: i, ...scriptUse(script(m[2]) ?? '') });
            }
        }
        // [Cookies] names and capture lines from the entry's sections.
        const staticCookies: string[] = [];
        const captureLine = new Map<string, number>();
        let section = '';
        for (let i = e.line + 1; i <= e.endLine && i < lines.length; i++) {
            const s = SECTION.exec(lines[i]);
            if (s) {
                section = s[1];
                continue;
            }
            const k = KEY.exec(lines[i]);
            if (k && section === 'Cookies') {
                staticCookies.push(k[1]);
            } else if (k && section === 'Captures') {
                captureLine.set(k[1], i);
            } else if (section === 'Options') {
                const v = VARIABLE_OPTION.exec(lines[i])?.[1];
                if (v) {
                    producer.set(v, { entry: e.index, kind: 'capture', line: i });
                }
            }
        }
        const r = result(e.line + 1);
        const call = r?.calls.at(-1);
        const sent = new Set(staticCookies);
        for (const c of call?.request.cookies ?? []) {
            sent.add(c.name);
        }
        for (const h of call?.request.headers ?? []) {
            if (h.name.toLowerCase() === 'cookie') {
                cookieNames(h.value).forEach((n) => sent.add(n));
            }
        }
        const set = new Set<string>();
        for (const c of r?.calls ?? []) {
            for (const h of c.response.headers) {
                if (h.name.toLowerCase() === 'set-cookie') {
                    set.add(h.value.split('=')[0].trim());
                }
            }
        }

        // Before hooks run first: what they read comes from earlier steps, what they set the request can use.
        for (const h of hooks.filter((x) => x.phase === 'before')) {
            h.cookies.forEach((c) => {
                sent.add(c);
                set.add(c);
            });
            h.reads.filter((v) => !v.startsWith('steps.')).forEach((v) => use(e.index, v));
            h.writes.forEach((v) => producer.set(v, { entry: e.index, kind: 'hook', line: h.line }));
        }
        e.uses.forEach((v) => use(e.index, v));
        for (const c of sent) {
            const from = cookieSetter.get(c);
            if (from !== undefined && from !== e.index) {
                edges.push({ from, to: e.index, variable: c, kind: 'cookie' });
            }
        }
        e.captures.forEach((v) => producer.set(v, { entry: e.index, kind: 'capture', line: captureLine.get(v) ?? e.line }));
        for (const h of hooks.filter((x) => x.phase === 'after')) {
            h.cookies.forEach((c) => set.add(c));
            h.reads.filter((v) => !v.startsWith('steps.')).forEach((v) => use(e.index, v));
            h.writes.forEach((v) => producer.set(v, { entry: e.index, kind: 'hook', line: h.line }));
        }
        set.forEach((c) => cookieSetter.set(c, e.index));

        const values: Record<string, string> = {};
        for (const c of r?.captures ?? []) {
            values[c.name] = typeof c.value === 'string' ? c.value : JSON.stringify(c.value);
        }
        nodes.push({
            index: e.index,
            label: entryLabel(e),
            line: e.line,
            reads: e.uses,
            captures: e.captures,
            hooks,
            cookiesSent: [...sent],
            cookiesSet: [...set],
            values
        });
    }
    return {
        nodes,
        inputs: [...inputs.entries()].map(([name, usedBy]) => ({ name, usedBy, where: where(name) })),
        edges
    };
}

/** The data flow as a Mermaid flowchart: captures solid, hook values thick, cookies dotted; levels and files as nested subgraphs. */
export function dataFlowToMermaid(p: DataFlow, fileLabel = 'file'): string {
    const out = ['flowchart TD'];
    const q = (s: string) => s.replace(/"/g, '#quot;').replace(/</g, '#lt;').replace(/>/g, '#gt;');
    const id = (s: string) => s.replace(/[^A-Za-z0-9_]/g, '_');
    const levels = p.levels ?? [];
    const input = (i: FlowInput) => `in_${id(i.name)}(["${q(i.name)}${i.where ? ` · ${q(i.where.source)}` : ' · not defined'}"])`;
    const inner: string[] = [];
    for (const n of p.nodes) {
        const hooks = n.hooks.map((h) => `@${h.phase} ${h.script}`).join(', ');
        inner.push(`e${n.index}["${n.index}. ${q(n.label)}${hooks ? `<br/><small>${q(hooks)}</small>` : ''}"]`);
    }
    if (levels.length === 0) {
        p.inputs.forEach((i) => out.push(`    ${input(i)}`));
        inner.forEach((l) => out.push(`    ${l}`));
    } else {
        // Each level holds its own inputs and the next level; the project holds the file too.
        const atLevel = (k: number) => p.inputs.filter((i) => (i.where?.level ?? levels.length - 1) === k);
        let depth = 1;
        levels.forEach((l, k) => {
            const pad = '    '.repeat(depth);
            out.push(`${pad}subgraph lvl${k}["${q(`${l.kind} ${l.label}`)}"]`);
            atLevel(k).forEach((i) => out.push(`${pad}    ${input(i)}`));
            depth++;
        });
        const pad = '    '.repeat(depth);
        out.push(`${pad}subgraph file["${q(fileLabel)}"]`);
        inner.forEach((l) => out.push(`${pad}    ${l}`));
        out.push(`${pad}end`);
        for (let k = levels.length - 1; k >= 0; k--) {
            out.push(`${'    '.repeat(k + 1)}end`);
        }
    }
    for (let k = 1; k < p.nodes.length; k++) {
        out.push(`    e${p.nodes[k - 1].index} ~~~ e${p.nodes[k].index}`);
    }
    for (const e of p.edges) {
        const label = q(e.kind === 'cookie' ? `cookie ${e.variable}` : e.variable);
        out.push(e.kind === 'capture' ? `    e${e.from} -- "${label}" --> e${e.to}`
            : e.kind === 'hook' ? `    e${e.from} == "${label}" ==> e${e.to}`
                : `    e${e.from} -. "${label}" .-> e${e.to}`);
    }
    for (const i of p.inputs) {
        for (const u of i.usedBy) {
            out.push(`    in_${id(i.name)} --> e${u}`);
        }
    }
    if (p.called) {
        for (const c of p.called) {
            const cid = `run_${id(c.name)}`;
            out.push(`    subgraph ${cid}["${q(c.name)}"]`);
            c.steps.forEach((s) => out.push(`        ${cid}_${s.index}["${s.index}. ${q(s.label)}"]`));
            if (c.steps.length === 0) {
                out.push(`        ${cid}_0[["${q(c.name)}"]]`);
            }
            out.push('    end');
            for (const by of c.callers) {
                out.push(`    e${by.entry} -. "@${by.phase} hurl.run${by.loop ? ' (loop)' : ''}" .-> ${cid}`);
            }
        }
    } else {
        for (const n of p.nodes) {
            for (const h of n.hooks) {
                for (const f of h.runs) {
                    out.push(`    run_${id(f)}[["${q(f)}"]]`);
                    out.push(`    e${n.index} -. "@${h.phase} hurl.run" .-> run_${id(f)}`);
                }
            }
        }
    }
    return out.join('\n') + '\n';
}
