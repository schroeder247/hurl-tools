/**
 * Draws a file's pipeline. At rest it is quiet: the requests, the data between them
 * (bundled per producer, labels on hover), and folded boxes for the workspace levels and
 * the files the hooks call, each with a count. Hovering a request or a value lights up
 * its lineage: the values it reads appear with their edges, in their level's colour. The
 * toolbar turns data flow, calls and sources on or off, filters sources by level, and
 * switches between the file alone and the whole workspace. Everything is clickable (it
 * opens what defines it) and has a right-click menu. Pure: no `vscode`, so it is unit-tested.
 */
import { DataFlow, FlowInput, FlowLevel } from './dataFlow';

export interface PipelineOptions {
    /** Data between requests, `hurl.run` calls, values from outside the file. */
    flow: boolean;
    calls: boolean;
    sources: boolean;
    /** The file alone (sources as one row), or the workspace levels as nested boxes. */
    fit: 'file' | 'workspace';
    /** Show the sources of one level only (index into the levels). */
    level?: number;
    /** Draw every source edge and label, not only on hover. */
    focus: boolean;
}

export const DEFAULT_OPTIONS: PipelineOptions = { flow: true, calls: true, sources: true, fit: 'workspace', focus: false };

export interface PipelineView {
    /** The file's base name, for its box. */
    fileLabel: string;
    file: string;
    /** The active profile of the project, if any, and the ones it could switch to. */
    profile?: string;
    profiles: string[];
    /** Last result per request index. */
    state: Map<number, 'ok' | 'ko'>;
    /** Boxes the user opened: a level's folder or `run:<name>` for a called file. Everything else starts folded. */
    expanded: Set<string>;
    options?: PipelineOptions;
    /** Whether `dir/.hurl/settings.json` exists (else a level box reveals its `.hurl/` folder). */
    hasSettings: (dir: string) => boolean;
}

const esc = (s: string | number | undefined) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const short = (s: string, n: number) => (s.length > n ? s.slice(0, n - 1) + '…' : s);
const baseName = (f: string) => f.split(/[\\/]/).pop() ?? f;
const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`;
const textW = (s: string, px = 6.4) => s.length * px;
const LEVEL_COLORS = ['purple', 'yellow', 'red'];
/** Project purple, the level above yellow, then red, and round again. */
export const levelColor = (k: number, count: number) => `var(--vscode-charts-${LEVEL_COLORS[(count - 1 - k) % LEVEL_COLORS.length]})`;

/** What a click or the context menu opens: a file and line, a folder, or a command. */
interface Target {
    file?: string;
    line?: number;
    character?: number;
    folder?: string;
    command?: string;
}

function target(t: Target | undefined): string {
    if (!t || (!t.file && !t.folder && !t.command)) {
        return '';
    }
    const attrs = [
        t.file ? ` data-file="${esc(t.file)}"` : '',
        t.line !== undefined ? ` data-line="${t.line}"` : '',
        t.character ? ` data-ch="${t.character}"` : '',
        t.folder ? ` data-folder="${esc(t.folder)}"` : '',
        t.command ? ` data-cmd="${esc(t.command)}"` : ''
    ].join('');
    const where = t.file ?? t.folder;
    const ctx = where ? ` data-vscode-context="${esc(JSON.stringify({ webviewSection: 'pipelineItem', path: where, line: t.line, character: t.character, preventDefaultContextMenuItems: true }))}"` : '';
    return ` tabindex="0" role="button"${attrs}${ctx}`;
}

const toggle = (key: string, open: boolean, what: string) => ` data-toggle="${esc(key)}" tabindex="0" role="button" aria-expanded="${open}" aria-label="${esc(`${open ? 'Fold' : 'Open'} ${what}`)}"`;

/** The level an input belongs to: where it is defined, else the project. */
function levelOf(i: FlowInput, levels: FlowLevel[]): number {
    return i.where?.level ?? levels.length - 1;
}

export function renderGroupedPipeline(p: DataFlow, v: PipelineView, nonce: string): string {
    const o = v.options ?? DEFAULT_OPTIONS;
    const allLevels: FlowLevel[] = p.levels?.length ? p.levels : [{ dir: '', label: 'project', kind: 'project' }];
    const L = allLevels.length;
    const nested = o.fit === 'workspace';
    const called = o.calls ? p.called ?? [] : [];
    const inputs = o.sources ? p.inputs.filter((i) => o.level === undefined || levelOf(i, allLevels) === o.level) : [];
    // Levels the file takes nothing from are left out; the project always shows.
    const shown = allLevels.map((_, k) => k).filter((k) => k === L - 1 || p.inputs.some((i) => levelOf(i, allLevels) === k));
    const S = nested ? shown.length : 0;
    const nodeW = 300, nodeH = 46, gapY = 22, pad = 12, titleH = 26, chipH = 20, chipGap = 6, inset = 12;
    const idx = new Map(p.nodes.map((n, i) => [n.index, i]));

    // Data between requests, bundled: one lane per producer, a branch into each consumer.
    const bundles = new Map<string, { from: number; kind: string; vars: string[]; to: number[]; line?: number }>();
    if (o.flow) {
        for (const e of p.edges) {
            const key = `${e.from}:${e.kind}`;
            const b = bundles.get(key) ?? { from: e.from, kind: e.kind, vars: [], to: [], line: e.line };
            if (!b.vars.includes(e.variable)) {
                b.vars.push(e.variable);
            }
            if (!b.to.includes(e.to)) {
                b.to.push(e.to);
            }
            bundles.set(key, b);
        }
    }
    const lanes = 18 * Math.max(bundles.size, 1) + 90;
    // One trunk per level on the left, 10px apart, nearest level next to the requests.
    const trunkLevels = allLevels.map((_, k) => k).filter((k) => inputs.some((i) => levelOf(i, allLevels) === k));
    const gutter = 20 + 10 * trunkLevels.length;
    const fileW = pad + gutter + nodeW + lanes;
    const callW = 240, callGap = 50;
    const innerW = fileW + (called.length ? callGap + callW : 0);
    const width = innerW + 2 * (8 + inset * S);
    const boxX = (s: number) => 8 + inset * s;
    const boxW = (s: number) => width - 2 * boxX(s);
    const parts: string[] = [];
    const chips: string[] = [];
    const later: string[] = [];
    /** Where each value's edges start: its chip, or its level's summary chip when folded. */
    const anchor = new Map<string, { x: number; y: number; color: string }>();
    /** Where each level's trunk starts: its summary chip. */
    const levelAnchor = new Map<number, { x: number; y: number; color: string }>();

    /** Each level's summary chip, then its values when open; wraps within [x0, right]. Returns the next y. */
    const sourceRow = (ks: number[], x0: number, right: number, y0: number): number => {
        let x = x0, y = y0;
        const place = (w: number) => {
            if (x + w > right && x > x0) {
                x = x0;
                y += chipH + chipGap;
            }
            const at = x;
            x += w + chipGap;
            return at;
        };
        for (const k of ks) {
            const l = allLevels[k];
            const mine = inputs.filter((i) => levelOf(i, allLevels) === k);
            if (!mine.length) {
                continue;
            }
            const color = levelColor(k, L);
            const key = l.dir || `level:${k}`;
            const open = v.expanded.has(key);
            const missing = mine.filter((i) => !i.where).length;
            const label = `${nested ? '' : `${l.label} · `}${plural(mine.length, 'value')}${missing ? ` · ${missing} not defined` : ''} ${open ? '▾' : '▸'}`;
            const w = textW(label) + 20;
            const sx = place(w);
            const names = mine.map((i) => i.name).join(' ');
            chips.push(`<g class="chip sum${missing ? ' missing' : ''}" data-v="${esc(names)}" style="--c:${color}"${toggle(key, open, `${l.label} values`)}><title>${esc(`${l.kind} ${l.label}: ${mine.map((i) => i.name).join(', ')}\nClick to ${open ? 'fold' : 'list'} them.`)}</title><rect x="${sx}" y="${y}" width="${w}" height="${chipH}" rx="10"/><text x="${sx + 10}" y="${y + 14}">${esc(label)}</text></g>`);
            for (const i of mine) {
                anchor.set(i.name, { x: sx + 14, y: y + chipH, color });
            }
            levelAnchor.set(k, { x: sx + 14, y: y + chipH, color });
            if (!open) {
                continue;
            }
            for (const i of mine) {
                const where = i.where?.source ?? 'not defined';
                const text = `${short(i.name, 20)} · ${short(where, 30)}${i.where?.alsoIn?.length ? ' ⇅' : ''}`;
                const cw = textW(text) + 20;
                const cx = place(cw);
                const secret = where === 'secret';
                const also = i.where?.alsoIn?.length ? `\nAlso defined in ${i.where.alsoIn.join(', ')}; the nearest level wins.` : '';
                const tip = `{{${i.name}}} from ${where}${i.where?.file ? `\n${i.where.file}${i.where.line !== undefined ? `:${i.where.line + 1}` : ''}` : ''}${also}\nUsed by request ${i.usedBy.join(', ')}`;
                const t: Target | undefined = secret ? { command: 'hurl.variables.focus' } : i.where?.file ? { file: i.where.file, line: i.where.line, character: i.where.character } : undefined;
                chips.push(`<g class="chip${i.where ? '' : ' missing'}" data-v="${esc(i.name)}" style="--c:${color}"${target(t)}><title>${esc(tip)}</title><rect x="${cx}" y="${y}" width="${cw}" height="${chipH}" rx="10"/><text x="${cx + 10}" y="${y + 14}">${secret ? '🔒 ' : ''}${esc(text)}</text></g>`);
                anchor.set(i.name, { x: cx + 14, y: y + chipH, color });
            }
        }
        return x === x0 ? y : y + chipH + 10;
    };

    // Levels: nested boxes (workspace fit) or one row of sources (file fit).
    const boxTop: number[] = [];
    let y = 8;
    const levelTitle = (k: number, x: number, ty: number) => {
        const l = allLevels[k];
        const settings = l.dir && v.hasSettings(l.dir) ? `${l.dir}/.hurl/settings.json` : undefined;
        const open: Target = settings ? { file: settings, line: 0 } : l.dir ? { folder: `${l.dir}/.hurl` } : {};
        const title = `${l.kind === 'workspace' ? 'Workspace' : 'Project'} ${l.label}${l.kind === 'project' && v.profile ? ` · ${v.profile}` : ''}`;
        const names = p.inputs.filter((i) => levelOf(i, allLevels) === k).map((i) => i.name).join(' ');
        later.push(`<g class="boxtitle lvl" data-v="${esc(names)}" style="--c:${levelColor(k, L)}"${target(open)}><title>${esc(`${title}\n${settings ?? l.dir}\nClick to open, right-click for more.`)}</title><text x="${x}" y="${ty}">${esc(title)}</text></g>`);
        return textW(title, 7.2) + 14;
    };
    if (nested) {
        shown.forEach((k, s) => {
            boxTop[s] = y;
            const tw = levelTitle(k, boxX(s) + pad, y + 17);
            const right = boxX(s) + boxW(s) - pad;
            // The level's sources sit on its title line when they fit, else below it.
            const ny = sourceRow([k], boxX(s) + pad + tw, right, y + 3);
            y = Math.max(y + titleH, ny);
        });
    } else if (inputs.length) {
        later.push(`<text class="count" x="8" y="${y + 14}">Sources</text>`);
        y = sourceRow(allLevels.map((_, k) => k), 66, width - 8, y) + 2;
    }

    // The file: its requests in run order.
    const fx = nested ? boxX(S - 1) + pad : 8, fy = y + 4;
    const nx = fx + pad + gutter;
    const ny = (i: number) => fy + titleH + 12 + i * (nodeH + gapY);
    const fileH = titleH + 12 + Math.max(p.nodes.length, 1) * (nodeH + gapY);
    later.push(`<g class="boxtitle"${target({ file: v.file, line: 0 })}><title>${esc(v.file)}</title><text class="fname" x="${fx + pad}" y="${fy + 17}">${esc(v.fileLabel)}</text></g>`);
    parts.push(`<rect class="box file" x="${fx}" y="${fy}" width="${fileW}" height="${fileH}" rx="6"/>`);
    for (let i = 1; i < p.nodes.length; i++) {
        parts.push(`<line class="spine" x1="${nx + nodeW / 2}" y1="${ny(i - 1) + nodeH}" x2="${nx + nodeW / 2}" y2="${ny(i)}"/>`);
    }
    [...bundles.values()].forEach((b, k) => {
        const a = idx.get(b.from)!;
        const tos = b.to.map((t) => idx.get(t)!).sort((m, n) => m - n);
        const x0 = nx + nodeW, lane = x0 + 16 + 18 * k;
        const y0 = ny(a) + nodeH / 2 + 4;
        const last = ny(tos[tos.length - 1]) + nodeH / 2 - 4;
        const what = b.kind === 'cookie' ? `cookie ${b.vars.join(', ')}` : b.vars.join(', ');
        const how = b.kind === 'capture' ? 'captured by' : b.kind === 'hook' ? 'set by a hook of' : 'set by';
        const tip = `${what}: ${how} request ${b.from}, used by request ${b.to.join(', ')}`;
        const d = [`M${x0} ${y0} H${lane - 4} Q${lane} ${y0} ${lane} ${y0 + 4} V${last}`];
        for (const t of tos) {
            const ty = ny(t) + nodeH / 2 - 4;
            d.push(`M${lane} ${ty - 4} Q${lane} ${ty} ${lane - 4} ${ty} H${x0 + 4}`);
            d.push(`M${lane - 2.5} ${ty - 6} a2.5 2.5 0 1 0 5 0 a2.5 2.5 0 1 0 -5 0`);
        }
        const line = b.line ?? p.nodes[a]?.line;
        parts.push(`<g class="edge ${b.kind}" data-v="${esc(b.vars.join(' '))}"${target({ file: v.file, line })}><title>${esc(tip)}</title><path class="flow" d="${d.join(' ')}"/>${tos.map((t) => `<path class="arrow" d="M${x0 + 10} ${ny(t) + nodeH / 2 - 4} H${x0 + 4}" marker-end="url(#m)"/>`).join('')}
</g>`);
    });
    // Sources: one trunk per level down the left, a stub and a dot at each request that
    // reads from it. Hovering a value draws its own path over the trunk, in its level's colour.
    const trunkX = (k: number) => nx - 12 - 10 * (trunkLevels.length - 1 - trunkLevels.indexOf(k));
    for (const k of trunkLevels) {
        const a = levelAnchor.get(k);
        if (!a) {
            continue;
        }
        const mine = inputs.filter((i) => levelOf(i, allLevels) === k);
        const readers = [...new Set(mine.flatMap((i) => i.usedBy))].map((u) => idx.get(u)).filter((u): u is number => u !== undefined).sort((m, n) => m - n);
        if (!readers.length) {
            continue;
        }
        const tx = trunkX(k);
        const by = a.y + 6 + 2 * trunkLevels.indexOf(k);
        const last = ny(readers[readers.length - 1]) + nodeH / 2;
        const dir = tx < a.x ? -1 : 1;
        parts.push(`<path class="trunk" data-v="${esc(mine.map((i) => i.name).join(' '))}" style="--c:${a.color}" d="M${a.x} ${a.y} V${by} H${tx - dir * 4} Q${tx} ${by} ${tx} ${by + 4} V${last}"><title>${esc(`${allLevels[k].kind} ${allLevels[k].label}: ${mine.map((i) => i.name).join(', ')}`)}</title></path>`);
        for (const r of readers) {
            const n = p.nodes[r];
            const vars = mine.filter((i) => i.usedBy.includes(n.index)).map((i) => i.name);
            const ty = ny(r) + nodeH / 2;
            parts.push(`<g class="stub" data-v="${esc(vars.join(' '))}" style="--c:${a.color}" tabindex="0" role="button" data-pin="1"><title>${esc(`${vars.join(', ')} from ${allLevels[k].label} → request ${n.index}`)}</title><rect class="hitarea" x="${tx - 6}" y="${ty - 6}" width="${nx - tx + 6}" height="12"/><circle cx="${tx}" cy="${ty}" r="2.5"/><path d="M${tx} ${ty} H${nx - 1}" marker-end="url(#m)"/></g>`);
        }
        for (const i of mine) {
            const c = anchor.get(i.name) ?? a;
            for (const u of i.usedBy) {
                const ui = idx.get(u);
                if (ui === undefined) {
                    continue;
                }
                const ty = ny(ui) + nodeH / 2;
                const d2 = tx < c.x ? -1 : 1;
                parts.push(`<path class="src${i.where ? '' : ' missing'}" data-v="${esc(i.name)}" style="--c:${a.color}" d="M${c.x} ${c.y} V${by} H${tx - d2 * 4} Q${tx} ${by} ${tx} ${by + 4} V${ty - 4} Q${tx} ${ty} ${tx + 4} ${ty} H${nx - 1}" marker-end="url(#m)"/>`);
            }
        }
    }
    for (const n of p.nodes) {
        const i = idx.get(n.index)!;
        const fromSources = inputs.filter((x) => x.usedBy.includes(n.index) && trunkLevels.includes(levelOf(x, allLevels))).map((x) => x.name);
        const fromSteps = [...bundles.values()].filter((b) => b.to.includes(n.index));
        const ly = ny(i) - 4;
        if (fromSources.length) {
            parts.push(`<text class="var lbl" data-v="${esc(fromSources.join(' '))}" x="${nx + 4}" y="${ly}">${esc(short(fromSources.join(', '), fromSteps.length ? 20 : 44))}</text>`);
        }
        if (fromSteps.length) {
            const text = fromSteps.map((b) => `${b.kind === 'cookie' ? 'cookie ' : ''}${b.vars.filter((x) => p.edges.some((e) => e.from === b.from && e.to === n.index && e.variable === x)).join(', ')} ← ${b.from}`).join(' · ');
            const names = fromSteps.flatMap((b) => b.vars);
            parts.push(`<text class="var lbl" data-v="${esc(names.join(' '))}" x="${nx + nodeW - 4}" y="${ly}" text-anchor="end">${esc(short(text, fromSources.length ? 24 : 44))}</text>`);
        }
        const writes = [...new Set([...n.captures, ...n.hooks.flatMap((h) => h.writes)])];
        const persists = n.hooks.flatMap((h) => h.persists);
        const hookCookies = n.hooks.flatMap((h) => h.cookies);
        const sub = [
            n.hooks.length ? n.hooks.map((h) => `@${h.phase} ${h.script}`).join(' ') : '',
            writes.length ? `sets ${writes.join(', ')}` : '',
            persists.length ? `saves ${persists.join(', ')} → .env` : ''
        ].filter(Boolean).join(' · ');
        const tip = [
            `${n.index}. ${n.label}`,
            n.reads.length ? `reads ${n.reads.join(', ')}` : '',
            writes.length ? `sets ${writes.join(', ')}` : '',
            persists.length ? `saves ${persists.join(', ')} to .hurl/.env (vars.persist)` : '',
            n.cookiesSet.length ? `cookies set: ${n.cookiesSet.join(', ')}${hookCookies.length ? ` (by hooks: ${hookCookies.join(', ')})` : ''}` : '',
            n.cookiesSent.length ? `cookies sent: ${n.cookiesSent.join(', ')}` : '',
            ...Object.entries(n.values).map(([k, val]) => `${k} = ${short(val, 80)}`),
            ...n.hooks.map((h) => `@${h.phase} ${h.script}${h.writes.length ? `: sets ${h.writes.join(', ')}` : ''}${h.reads.length ? `; reads ${h.reads.join(', ')}` : ''}${h.cookies.length ? `; cookies ${h.cookies.join(', ')}` : ''}${h.runs.length ? `; runs ${h.runs.join(', ')}` : ''}`)
        ].filter(Boolean).join('\n');
        const vars = [...n.reads, ...writes, ...n.cookiesSet, ...n.cookiesSent, ...n.hooks.flatMap((h) => h.runs.map((r) => `run:${r}`))];
        parts.push(`<g class="node ${v.state.get(n.index) ?? ''}" data-v="${esc([...new Set(vars)].join(' '))}"${target({ file: v.file, line: n.line })}><title>${esc(tip)}</title><rect x="${nx}" y="${ny(i)}" width="${nodeW}" height="${nodeH}" rx="6"/>
<text class="name" x="${nx + 12}" y="${ny(i) + 19}">${n.index}. ${esc(short(n.label, 38))}</text>
<text class="sub" x="${nx + 12}" y="${ny(i) + 35}">${esc(short(sub, 50))}</text></g>`);
    }

    // Called files beside the file: folded to a title and a count until opened. The call
    // goes out to the file and its captures come back to the hook that called it.
    let cy = fy;
    const cx = fx + fileW + callGap;
    for (const c of called) {
        const key = `run:${c.name}`;
        const open = v.expanded.has(key);
        const rows = open ? Math.max(c.steps.length, 1) : 0;
        const h = titleH + (rows ? rows * 20 + 6 : 0);
        const loops = c.callers.some((x) => x.loop);
        const title = `${short(c.file ? baseName(c.file) : c.name, 22)}${loops ? ' ↻' : ''}`;
        const lineage = [key, ...c.captures, ...c.callers.flatMap((x) => x.writes)];
        parts.push(`<g class="hit" data-v="${esc(lineage.join(' '))}"><rect class="box called" x="${cx}" y="${cy}" width="${callW}" height="${h}" rx="6"/></g>`);
        later.push(`<g class="boxtitle" data-v="${esc(lineage.join(' '))}"${target(c.file ? { file: c.file, line: 0 } : undefined)}><title>${esc(`${c.name}${c.project ? ` (project ${c.project})` : ''}${c.file ? `\n${c.file}` : '\nnot found'}${c.captures.length ? `\nReturns ${c.captures.join(', ')}` : ''}\nCalled with hurl.run${loops ? ' in a loop' : ''} by ${c.callers.map((x) => `request ${x.entry} (@${x.phase} ${x.script})`).join(', ')}`)}</title><text class="fname" x="${cx + pad}" y="${cy + 17}">${esc(title)}</text></g>
<g class="badge"${toggle(key, open, c.name)}><title>${open ? 'Fold' : 'List the steps'}</title><text x="${cx + callW - pad}" y="${cy + 17}" text-anchor="end">${esc(`${c.project ? `${short(c.project, 10)} · ` : ''}${c.file ? plural(c.steps.length, 'step') : 'not found'} ${open ? '▾' : '▸'}`)}</text></g>`);
        if (open) {
            c.steps.forEach((s, k) => {
                parts.push(`<g class="step" data-v="${esc(s.captures.join(' '))}"${target(c.file ? { file: c.file, line: s.line } : undefined)}><title>${esc(`${s.index}. ${s.label}${s.captures.length ? `\ncaptures ${s.captures.join(', ')}` : ''}`)}</title><text x="${cx + pad}" y="${cy + titleH + 14 + k * 20}">${s.index}. ${esc(short(s.label, 30))}</text></g>`);
            });
        }
        for (const by of c.callers) {
            const ui = idx.get(by.entry);
            if (ui === undefined) {
                continue;
            }
            const sx = nx + nodeW, sy = ny(ui) + nodeH - 8;
            const ex = fx + fileW;
            const t: Target | undefined = by.scriptFile ? { file: by.scriptFile, line: by.scriptLine } : undefined;
            const back = c.captures.length ? `${c.captures.join(', ')}${by.writes.length ? ` → ${by.writes.join(', ')}` : ''}` : '';
            const tip = `@${by.phase} ${by.script} calls ${c.name}${by.loop ? ' in a loop' : ''}${back ? `; gets back ${back}` : ''}. Click to open the call.`;
            parts.push(`<g class="edge call" data-v="${esc([key, ...c.captures, ...by.writes].join(' '))}"${target(t)}><title>${esc(tip)}</title><path class="flow" d="M${sx} ${sy} H${ex} C${cx - 20} ${sy}, ${cx - 20} ${cy + 11}, ${cx} ${cy + 11}" marker-end="url(#m)"/>${back ? `<path class="flow ret" d="M${cx} ${cy + 17} C${cx - 26} ${cy + 17}, ${cx - 26} ${sy + 5}, ${ex} ${sy + 5} H${sx + 4}" marker-end="url(#m)"/>` : ''}
<text class="var" x="${ex + 6}" y="${sy + 16}">${esc(short(`${by.loop ? '×n ' : ''}${back || 'hurl.run'}`, 30))}</text></g>`);
        }
        cy += h + 10;
    }

    // Close the boxes from the inside out.
    const contentBottom = Math.max(fy + fileH, cy - 10);
    if (nested) {
        for (let s = S - 1; s >= 0; s--) {
            const k = shown[s];
            const bottom = contentBottom + pad * (S - s);
            const names = p.inputs.filter((i) => levelOf(i, allLevels) === k).map((i) => i.name).join(' ');
            parts.unshift(`<rect class="box level" data-v="${esc(names)}" x="${boxX(s)}" y="${boxTop[s]}" width="${boxW(s)}" height="${bottom - boxTop[s]}" rx="8" style="--c:${levelColor(k, L)}"/>`);
        }
    }
    const height = contentBottom + (nested ? pad * S : 0) + 10;

    const hookValues = new Set(p.nodes.flatMap((n) => n.hooks.flatMap((h) => h.writes))).size;
    const cookies = new Set(p.nodes.flatMap((n) => [...n.cookiesSet, ...n.cookiesSent])).size;
    const missing = p.inputs.filter((i) => !i.where).length;
    const btn = (opt: string, on: boolean, label: string, tip: string) => `<button class="tg${on ? ' on' : ''}" data-opt="${opt}" aria-pressed="${on}" title="${esc(`${tip} (${on ? 'on' : 'off'})`)}"><span class="ck">${on ? '✓' : ''}</span>${esc(label)}</button>`;
    const counts = [
        plural(new Set(p.nodes.flatMap((n) => n.captures)).size, 'capture'),
        hookValues ? plural(hookValues, 'hook value') : '',
        cookies ? plural(cookies, 'cookie') : '',
        p.called?.length ? plural(p.called.length, 'called file') : '',
        plural(p.inputs.length, 'input'),
        missing ? `<span class="warn">${missing} not defined</span>` : ''
    ].filter(Boolean).join(' · ');

    return `<!DOCTYPE html><html><head><meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-${nonce}';">
<style>
body{font-family:var(--vscode-font-family);color:var(--vscode-foreground);padding:8px 12px}
.bar{display:flex;gap:6px;align-items:center;margin-bottom:4px;flex-wrap:wrap}.sep{width:1px;height:16px;background:var(--vscode-panel-border);margin:0 4px}
.stats{font-size:11px;color:var(--vscode-descriptionForeground);margin:0 0 6px}.warn{color:var(--vscode-editorWarning-foreground)}
button,select{background:transparent;color:var(--vscode-foreground);border:1px solid var(--vscode-panel-border);padding:2px 8px;border-radius:2px;cursor:pointer;font:inherit;font-size:12px}
button.tg{color:var(--vscode-descriptionForeground)}button.tg .ck{display:inline-block;width:1em}button.on{background:var(--vscode-button-background);color:var(--vscode-button-foreground);border-color:var(--vscode-button-background)}
select{background:var(--vscode-dropdown-background);color:var(--vscode-dropdown-foreground)}
svg{font-size:12px}
.box{fill:none}.hit .box.called{fill:transparent;pointer-events:all}.hitarea{fill:transparent;pointer-events:all}.box.level{stroke:var(--vscode-panel-border);stroke-width:1}.box.file{stroke:var(--vscode-panel-border)}.box.called{stroke:var(--vscode-panel-border);stroke-dasharray:4 3}
.boxtitle text{fill:var(--vscode-descriptionForeground)}.boxtitle.lvl text{font-size:11px;letter-spacing:.02em}.fname{font-weight:600;fill:var(--vscode-foreground)!important;font-family:var(--vscode-editor-font-family)}
.badge text,.count{fill:var(--vscode-descriptionForeground);font-size:11px}
.node rect{fill:var(--vscode-editor-background);stroke:var(--vscode-panel-border)}
.node.ok rect{stroke:var(--vscode-testing-iconPassed)}.node.ko rect{stroke:var(--vscode-testing-iconFailed)}
[role=button]{cursor:pointer}[role=button]:focus{outline:1px solid var(--vscode-focusBorder)}.node:hover rect{fill:var(--vscode-list-hoverBackground)}
.boxtitle:hover text,.badge:hover text,.step:hover text{text-decoration:underline}
.name{fill:var(--vscode-foreground);font-weight:600;font-family:var(--vscode-editor-font-family)}.sub{fill:var(--vscode-descriptionForeground);font-size:11px}
.step text{fill:var(--vscode-foreground);font-family:var(--vscode-editor-font-family);font-size:11px}
.spine{stroke:var(--vscode-panel-border);stroke-dasharray:2 3}
.flow,.arrow{fill:none;stroke-width:1.25;stroke:var(--vscode-descriptionForeground);stroke-opacity:.5}.edge:hover .flow{stroke-width:2.5}
.var{font-size:11px;fill:var(--vscode-foreground);display:none}svg.all .var{display:inline;fill:var(--vscode-descriptionForeground)}
.cookie .flow{stroke-dasharray:4 3}.call .flow{stroke-dasharray:6 3}.call .ret{stroke-dasharray:2 3}
.chip rect{fill:var(--vscode-editor-background);stroke:var(--vscode-panel-border)}.chip text{fill:var(--vscode-descriptionForeground);font-size:11px}.chip:hover rect{fill:var(--vscode-list-hoverBackground)}
.chip.missing rect{stroke:var(--vscode-editorWarning-foreground);stroke-dasharray:3 2}.chip.missing text{fill:var(--vscode-editorWarning-foreground)}
.trunk{fill:none;stroke:var(--vscode-descriptionForeground);stroke-opacity:.35;stroke-width:1.25}
.stub path{fill:none;stroke:var(--vscode-descriptionForeground);stroke-opacity:.45;stroke-width:1.25}.stub circle{fill:var(--vscode-descriptionForeground);fill-opacity:.6}
svg.focus .hl.trunk{stroke:var(--c);stroke-opacity:.35}svg.focus .hl.stub path{stroke:var(--c);stroke-opacity:1}svg.focus .hl.stub circle{fill:var(--c);fill-opacity:1}
.src{fill:none;stroke:var(--c);stroke-width:2;display:none}.src.missing{stroke:var(--vscode-editorWarning-foreground)}
/* Lineage: colour and labels come in only for what is lit. */
svg.focus [data-v]:not(.hl):not(.box){opacity:.15}svg.focus .src.hl{display:inline}
svg.focus .hl .var,svg.focus .var.lbl.hl{display:inline}
svg.focus .hl.chip rect,svg.focus .hl.box.level{stroke:var(--c)}svg.focus .hl.chip text,svg.focus .hl.lvl text{fill:var(--c)}
svg.focus .hl.capture .flow,svg.focus .hl.capture .arrow{stroke:var(--vscode-charts-blue);stroke-opacity:1}svg.focus .hl.hook .flow,svg.focus .hl.hook .arrow{stroke:var(--vscode-charts-green);stroke-opacity:1}
svg.focus .hl.cookie .flow,svg.focus .hl.cookie .arrow{stroke:var(--vscode-charts-orange);stroke-opacity:1}svg.focus .hl.call .flow{stroke:var(--vscode-foreground);stroke-opacity:.9}
</style></head><body>
<div class="bar">
${btn('flow', o.flow, 'Data flow', 'Values passed between requests')}${btn('calls', o.calls, 'Calls', 'Files run with hurl.run')}${btn('sources', o.sources, 'Sources', 'Values from .env, settings, profiles and secrets')}
<select id="level" title="Sources from one level" aria-label="Sources from one level"><option value="">All levels</option>${allLevels.map((l, k) => `<option value="${k}"${o.level === k ? ' selected' : ''}>${esc(`${l.kind} ${l.label}`)}</option>`).join('')}</select>
${btn('focus', o.focus, 'Labels', 'Show every label, not only on hover')}
<span class="sep"></span>${btn('fit-file', o.fit === 'file', 'File', 'Just this file')}${btn('fit-workspace', o.fit === 'workspace', 'Workspace', 'The workspace levels as boxes')}
<span class="sep"></span>${v.profiles.length ? `<button id="profile" title="Switch the project's profile">Profile: ${esc(v.profile ?? 'none')} ▾</button>` : ''}<button id="m">Copy as Mermaid</button></div>
<div class="stats">${plural(p.nodes.length, 'request')} · ${counts} · hover to trace a value, click to open it</div>
${p.nodes.length === 0 ? '<p class="stats">No requests in this file.</p>' : `<svg id="g" class="${o.focus ? 'all' : ''}" viewBox="0 0 ${width} ${height}" width="${width}" style="max-width:100%;height:auto" role="img" aria-label="Pipeline of ${plural(p.nodes.length, 'request')}">
<defs><marker id="m" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="5" markerHeight="5" orient="auto"><path d="M0 0L10 5L0 10z" fill="context-stroke"/></marker></defs>
${parts.join('\n')}
${chips.join('\n')}
${later.join('\n')}</svg>`}
<script nonce="${nonce}">
const vscode = acquireVsCodeApi();
// The page is drawn anew as the file changes: stay where it was scrolled to.
const at = vscode.getState();
if (at) scrollTo(at.x, at.y);
addEventListener('scroll', () => vscode.setState({ x: scrollX, y: scrollY }));
const svg = document.getElementById('g');
const open = (n) => vscode.postMessage({type:'open', file:n.dataset.file, line:n.dataset.line === undefined ? undefined : Number(n.dataset.line), character:n.dataset.ch === undefined ? undefined : Number(n.dataset.ch), folder:n.dataset.folder, cmd:n.dataset.cmd});
const act = (n, f) => {
  n.addEventListener('click', (ev) => { ev.stopPropagation(); f(); });
  n.addEventListener('keydown', (ev) => { if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); f(); } });
};
document.querySelectorAll('[data-toggle]').forEach(n => act(n, () => vscode.postMessage({type:'toggle', key:n.dataset.toggle})));
document.querySelectorAll('[data-file],[data-folder],[data-cmd]').forEach(n => { if (!n.dataset.toggle) act(n, () => open(n)); });
document.querySelectorAll('button[data-opt]').forEach(b => b.onclick = () => vscode.postMessage({type:'option', opt:b.dataset.opt}));
document.getElementById('level').onchange = (e) => vscode.postMessage({type:'option', opt:'level', value:e.target.value});
// Hover or focus a request, a value or an edge: light up its lineage, dim the rest.
const all = svg ? [...svg.querySelectorAll('[data-v]')] : [];
const words = (n) => (n.dataset.v || '').split(' ').filter(Boolean);
const light = (n) => {
  const mine = new Set(words(n));
  if (!mine.size) return;
  svg.classList.add('focus');
  all.forEach(m => m.classList.toggle('hl', m === n || words(m).some(w => mine.has(w))));
};
let pinned = null;
const dark = () => { if (pinned) { light(pinned); return; } svg.classList.remove('focus'); all.forEach(m => m.classList.remove('hl')); };
const HOVERABLE = '.node,.edge,.chip,.stub,.boxtitle,.step,.hit';
let over = null;
if (svg) {
  svg.addEventListener('pointerover', (ev) => {
    const n = ev.target.closest && ev.target.closest(HOVERABLE);
    if (n && n !== over && n.dataset.v !== undefined) { over = n; light(n); }
  });
  svg.addEventListener('pointerout', (ev) => {
    const to = ev.relatedTarget && ev.relatedTarget.closest ? ev.relatedTarget.closest(HOVERABLE) : null;
    if (to !== over) { over = null; dark(); }
  });
  svg.addEventListener('focusin', (ev) => { const n = ev.target.closest(HOVERABLE); if (n && n.dataset.v !== undefined) light(n); });
  svg.addEventListener('focusout', () => dark());
}
// Click a stub to pin its path; click it again or press Escape to let go.
document.querySelectorAll('[data-pin]').forEach(n => act(n, () => { pinned = pinned === n ? null : n; if (pinned) light(n); else dark(); }));
document.addEventListener('keydown', (ev) => { if (ev.key === 'Escape' && pinned) { pinned = null; dark(); } });
document.getElementById('m').onclick = () => vscode.postMessage({type:'mermaid'});
const prof = document.getElementById('profile');
if (prof) prof.onclick = () => vscode.postMessage({type:'profile'});
</script></body></html>`;
}
