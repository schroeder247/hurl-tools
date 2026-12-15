/**
 * Draws a file's pipeline as nested boxes: each workspace level holds the values it
 * defines and the next level in, the project holds the file, and files the hooks call
 * with `hurl.run` sit beside it. Values flow from the boxes they come from to the steps
 * that read them, coloured by level. Everything is clickable (it opens the line that
 * defines it) and has a right-click menu. Pure: no `vscode`, so it is unit-tested.
 */
import { DataFlow, FlowInput, FlowLevel } from './dataFlow';

export interface PipelineView {
    /** The file's base name, for its box. */
    fileLabel: string;
    file: string;
    /** The active profile of the project, if any, and the ones it could switch to. */
    profile?: string;
    profiles: string[];
    /** Last result per request index. */
    state: Map<number, 'ok' | 'ko'>;
    /** Boxes the user folded: a level's folder or a called file's name. */
    collapsed: Set<string>;
    /** Whether `dir/.hurl/settings.json` exists (else a level box reveals its `.hurl/` folder). */
    hasSettings: (dir: string) => boolean;
}

const esc = (s: string | number | undefined) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const short = (s: string, n: number) => (s.length > n ? s.slice(0, n - 1) + '…' : s);
const baseName = (f: string) => f.split(/[\\/]/).pop() ?? f;
const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`;
const LEVEL_COLORS = ['purple', 'yellow', 'red'];
/** Project purple, the level above yellow, then red, and round again. */
export const levelColor = (k: number, count: number) => `var(--vscode-charts-${LEVEL_COLORS[(count - 1 - k) % LEVEL_COLORS.length]})`;

/** What a click or the context menu opens: a file and line, a folder, or a command. */
interface Target {
    file?: string;
    line?: number;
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
        t.folder ? ` data-folder="${esc(t.folder)}"` : '',
        t.command ? ` data-cmd="${esc(t.command)}"` : ''
    ].join('');
    const where = t.file ?? t.folder;
    const ctx = where ? ` data-vscode-context="${esc(JSON.stringify({ webviewSection: 'pipelineItem', path: where, line: t.line, preventDefaultContextMenuItems: true }))}"` : '';
    return ` tabindex="0" role="button"${attrs}${ctx}`;
}

/** The level an input belongs to: where it is defined, else the project. */
function levelOf(i: FlowInput, levels: FlowLevel[]): number {
    return i.where?.level ?? levels.length - 1;
}

export function renderGroupedPipeline(p: DataFlow, v: PipelineView, nonce: string): string {
    const levels: FlowLevel[] = p.levels?.length ? p.levels : [{ dir: '', label: 'project', kind: 'project' }];
    const L = levels.length;
    const called = p.called ?? [];
    const nodeW = 300, nodeH = 50, gapY = 24, pad = 12, titleH = 26, chipH = 20, chipGap = 6, inset = 14;
    // One lane per input on the left of the requests.
    const gutter = Math.max(46, 20 + 6 * p.inputs.length);
    const lanes = 24 * Math.max(p.edges.length, 1) + 70;
    const fileW = pad + gutter + nodeW + lanes;
    const callW = 250, callGap = 56;
    const innerW = fileW + (called.length ? callGap + callW : 0);
    const width = innerW + 2 * (8 + inset * L);
    const boxX = (k: number) => 8 + inset * k;
    const boxW = (k: number) => width - 2 * boxX(k);
    const parts: string[] = [];
    const later: string[] = [];
    // Chips sit above the lines that leave them.
    const chips: string[] = [];

    // Levels, outermost first: a title band, then the chips of the values defined there.
    const chipAt = new Map<string, { x: number; y: number; w: number; color: string }>();
    const boxTop: number[] = [];
    let y = 8;
    levels.forEach((l, k) => {
        boxTop[k] = y;
        const color = levelColor(k, L);
        const mine = p.inputs.filter((i) => levelOf(i, levels) === k);
        const folded = v.collapsed.has(l.dir);
        const settings = l.dir && v.hasSettings(l.dir) ? `${l.dir}/.hurl/settings.json` : undefined;
        const open: Target = settings ? { file: settings, line: 0 } : l.dir ? { folder: `${l.dir}/.hurl` } : {};
        const title = `${l.kind === 'workspace' ? 'Workspace' : 'Project'} ${l.label}${l.kind === 'project' && v.profile ? ` · profile ${v.profile}` : ''}`;
        later.push(`<g class="boxtitle"${target(open)}><title>${esc(`${title}\n${settings ?? l.dir}\nClick to open, right-click for more.`)}</title>
<text class="lvl" x="${boxX(k) + pad}" y="${y + 17}" style="fill:${color}">${esc(title)}</text>
<text class="count" x="${boxX(k) + pad + 12 + title.length * 7.6}" y="${y + 17}">${esc(plural(mine.length, 'value'))}</text></g>`);
        if (l.dir) {
            later.push(`<g class="fold" data-toggle="${esc(l.dir)}" tabindex="0" role="button"><title>${folded ? 'Expand' : 'Collapse'}</title><text x="${boxX(k) + boxW(k) - pad - 10}" y="${y + 17}">${folded ? '▸' : '▾'}</text></g>`);
        }
        y += titleH;
        if (folded) {
            // Values in a folded box flow from its title.
            mine.forEach((i) => chipAt.set(i.name, { x: boxX(k) + pad, y: y - 8, w: 120, color }));
        } else if (mine.length) {
            let x = boxX(k) + pad;
            const right = boxX(k) + boxW(k) - pad;
            for (const i of mine) {
                const where = i.where?.source ?? 'not defined';
                const label = `${short(i.name, 22)} · ${short(where, 16)}`;
                const w = Math.min(240, label.length * 6.6 + 22);
                if (x + w > right && x > boxX(k) + pad) {
                    x = boxX(k) + pad;
                    y += chipH + chipGap;
                }
                const secret = i.where?.source === 'secret';
                const cls = i.where ? (secret ? ' secret' : '') : ' missing';
                const also = i.where?.alsoIn?.length ? `\nAlso defined in ${i.where.alsoIn.join(', ')} (${k === L - 1 || !i.where.alsoIn.length ? 'this one wins' : 'the nearest wins'})` : '';
                const tip = `{{${i.name}}} from ${where}${i.where?.file ? `\n${i.where.file}${i.where.line !== undefined ? `:${i.where.line + 1}` : ''}` : ''}${also}\nUsed by request ${i.usedBy.join(', ')}`;
                const t: Target | undefined = secret ? { command: 'hurl.variables.focus' } : i.where?.file ? { file: i.where.file, line: i.where.line } : undefined;
                chips.push(`<g class="chip${cls}" data-v="${esc(i.name)}"${target(t)}><title>${esc(tip)}</title><rect x="${x}" y="${y}" width="${w}" height="${chipH}" rx="10" style="stroke:${i.where ? color : ''}"/>
<text x="${x + 10}" y="${y + 14}">${secret ? '🔒 ' : ''}${esc(label)}${i.where?.alsoIn?.length ? ' ⇅' : ''}</text></g>`);
                chipAt.set(i.name, { x, y, w, color });
                x += w + chipGap;
            }
            y += chipH + 10;
        }
    });

    // The file: its requests in run order.
    const fx = boxX(L - 1) + pad, fy = y + 4;
    const nx = fx + pad + gutter;
    const ny = (i: number) => fy + titleH + 6 + i * (nodeH + gapY);
    const idx = new Map(p.nodes.map((n, i) => [n.index, i]));
    const fileH = titleH + 6 + Math.max(p.nodes.length, 1) * (nodeH + gapY);
    later.push(`<g class="boxtitle"${target({ file: v.file, line: 0 })}><title>${esc(v.file)}</title><text class="fname" x="${fx + pad}" y="${fy + 17}">${esc(v.fileLabel)}</text>
<text class="count" x="${fx + pad + 10 + v.fileLabel.length * 7.2}" y="${fy + 17}">${esc(plural(p.nodes.length, 'request'))}</text></g>`);
    parts.unshift(`<rect class="box file" x="${fx}" y="${fy}" width="${fileW}" height="${fileH}" rx="6"/>`);
    for (let i = 1; i < p.nodes.length; i++) {
        parts.push(`<line class="spine" x1="${nx + nodeW / 2}" y1="${ny(i - 1) + nodeH}" x2="${nx + nodeW / 2}" y2="${ny(i)}" marker-end="url(#a)"/>`);
    }
    // Data between requests: elbows on the right, one lane per edge.
    p.edges.forEach((e, k) => {
        const a = idx.get(e.from)!, b = idx.get(e.to)!;
        const x0 = nx + nodeW, lane = x0 + 22 + 24 * k;
        const y0 = ny(a) + nodeH / 2 + 6, y1 = ny(b) + nodeH / 2 - 6;
        const what = e.kind === 'cookie' ? `cookie ${e.variable}` : e.variable;
        const how = e.kind === 'capture' ? 'captured by' : e.kind === 'hook' ? 'set by a script hook of' : 'set by the response of';
        const line = e.line ?? p.nodes[a]?.line;
        parts.push(`<g class="edge ${e.kind}" data-v="${esc(e.variable)}"${target({ file: v.file, line })}><title>${esc(`${what}: ${how} request ${e.from}, used by request ${e.to}`)}</title><path class="flow" d="M${x0} ${y0} H${lane} V${y1} H${x0 + 4}" marker-end="url(#${e.kind})"/>
<text class="var" x="${lane + 4}" y="${(y0 + y1) / 2}">${esc(short(what, 22))}</text></g>`);
    });
    // Values from the boxes above, to each request that reads them: down from the chip,
    // left to its own lane beside the requests, down that lane, then into the request.
    p.inputs.forEach((i, j) => {
        const c = chipAt.get(i.name);
        if (!c) {
            return;
        }
        const lane = nx - 12 - 6 * j;
        const sx = c.x + Math.min(c.w / 2, 24), sy = c.y + chipH;
        const by = sy + 4 + (j % 3) * 2;
        const cls = i.where ? '' : ' missing';
        const r = 4;
        for (const u of i.usedBy) {
            const ui = idx.get(u);
            if (ui === undefined) {
                continue;
            }
            const ty = ny(ui) + nodeH / 2 + ((j % 5) - 2) * 3;
            const dir = lane < sx ? -1 : 1;
            const d = `M${sx} ${sy} V${by - r} Q${sx} ${by} ${sx + dir * r} ${by} H${lane - dir * r} Q${lane} ${by} ${lane} ${by + r} V${ty - r} Q${lane} ${ty} ${lane + r} ${ty} H${nx}`;
            parts.push(`<path class="in${cls}" data-v="${esc(i.name)}" style="stroke:${i.where ? c.color : ''}" d="${d}" marker-end="url(#i)"><title>${esc(`{{${i.name}}} → request ${u}`)}</title></path>`);
        }
    });
    for (const n of p.nodes) {
        const i = idx.get(n.index)!;
        const writes = [...n.captures, ...n.hooks.flatMap((h) => h.writes)];
        const io = [
            n.reads.length ? `reads ${n.reads.join(', ')}` : '',
            writes.length ? `sets ${writes.join(', ')}` : '',
            n.cookiesSet.length ? `cookie ← ${n.cookiesSet.join(', ')}` : '',
            n.cookiesSent.length ? `cookie → ${n.cookiesSent.join(', ')}` : ''
        ].filter(Boolean).join(' · ');
        const hooks = n.hooks.map((h) => `@${h.phase} ${h.script}`).join('  ');
        const tip = [
            `${n.index}. ${n.label}`,
            ...Object.entries(n.values).map(([k, val]) => `${k} = ${short(val, 80)}`),
            ...n.hooks.map((h) => `@${h.phase} ${h.script}${h.writes.length ? `: sets ${h.writes.join(', ')}` : ''}${h.reads.length ? `; reads ${h.reads.join(', ')}` : ''}${h.runs.length ? `; runs ${h.runs.join(', ')}` : ''}`)
        ].join('\n');
        const vars = [...n.reads, ...writes, ...n.cookiesSet, ...n.cookiesSent, ...n.hooks.flatMap((h) => h.runs.map((r) => `run:${r}`))];
        parts.push(`<g class="node ${v.state.get(n.index) ?? ''}" data-v="${esc(vars.join(' '))}"${target({ file: v.file, line: n.line })}><title>${esc(tip)}</title><rect x="${nx}" y="${ny(i)}" width="${nodeW}" height="${nodeH}" rx="6"/>
<text class="name" x="${nx + 12}" y="${ny(i) + 17}">${n.index}. ${esc(short(n.label, 38))}</text>
<text class="caps" x="${nx + 12}" y="${ny(i) + 31}">${esc(short(io, 54))}</text>
<text class="hooks" x="${nx + 12}" y="${ny(i) + 44}">${esc(short(hooks, 54))}</text></g>`);
    }

    // Called files, beside the file, each with its steps.
    let cy = fy + 18;
    const cx = fx + fileW + callGap;
    for (const c of called) {
        const folded = v.collapsed.has(`run:${c.name}`);
        const rows = folded ? 0 : Math.max(c.steps.length, 1);
        const h = titleH + rows * 22 + (rows ? 8 : 0);
        const loops = c.callers.some((x) => x.loop);
        parts.push(`<rect class="box called" x="${cx}" y="${cy}" width="${callW}" height="${h}" rx="6"/>`);
        later.push(`<g class="boxtitle" data-v="run:${esc(c.name)}"${target(c.file ? { file: c.file, line: 0 } : undefined)}><title>${esc(`${c.name}${c.file ? `\n${c.file}` : '\nnot found'}\ncalled with hurl.run by ${c.callers.map((x) => `request ${x.entry} (@${x.phase} ${x.script})`).join(', ')}`)}</title>
<text class="fname" x="${cx + pad}" y="${cy + 17}">${esc(short(c.file ? baseName(c.file) : c.name, 24))}${loops ? ' ↻' : ''}</text>${c.project ? `<text class="count" x="${cx + callW - pad - 18}" y="${cy + 17}" text-anchor="end">project ${esc(short(c.project, 14))}</text>` : ''}</g>
<g class="fold" data-toggle="run:${esc(c.name)}" tabindex="0" role="button"><title>${folded ? 'Expand' : 'Collapse'}</title><text x="${cx + callW - pad - 10}" y="${cy + 17}">${folded ? '▸' : '▾'}</text></g>`);
        if (!folded) {
            if (c.steps.length === 0) {
                parts.push(`<text class="muted small" x="${cx + pad}" y="${cy + titleH + 15}">${c.file ? 'no requests' : 'file not found'}</text>`);
            }
            c.steps.forEach((s, k) => {
                parts.push(`<g class="step"${target(c.file ? { file: c.file, line: s.line } : undefined)}><title>${esc(`${s.index}. ${s.label}`)}</title><text x="${cx + pad}" y="${cy + titleH + 15 + k * 22}">${s.index}. ${esc(short(s.label, 32))}</text></g>`);
            });
        }
        for (const by of c.callers) {
            const ui = idx.get(by.entry);
            if (ui === undefined) {
                continue;
            }
            const sx = nx + nodeW, sy = ny(ui) + nodeH - 8;
            const label = `@${by.phase} hurl.run${by.loop ? ' ×n' : ''}`;
            const t: Target | undefined = by.scriptFile ? { file: by.scriptFile, line: by.scriptLine } : undefined;
            parts.push(`<g class="edge call" data-v="run:${esc(c.name)}"${target(t)}><title>${esc(`${by.script} calls ${c.name}${by.loop ? ' in a loop' : ''}. Click to open the call.`)}</title><path class="flow" d="M${sx} ${sy} C${cx - 30} ${sy}, ${cx - 30} ${cy + 13}, ${cx} ${cy + 13}" marker-end="url(#call)"/>
<text class="var" x="${cx}" y="${cy - 5}">${esc(label)}</text></g>`);
        }
        cy += h + 24;
    }

    // Close the boxes from the inside out.
    const contentBottom = Math.max(fy + fileH, cy - 24);
    for (let k = L - 1; k >= 0; k--) {
        const bottom = contentBottom + pad * (L - k);
        parts.unshift(`<rect class="box level" x="${boxX(k)}" y="${boxTop[k]}" width="${boxW(k)}" height="${bottom - boxTop[k]}" rx="8" style="stroke:${levelColor(k, L)}"/>`);
    }
    const height = contentBottom + pad * L + 10;

    const kinds = (k: string) => p.edges.filter((e) => e.kind === k).length;
    const hookValues = new Set(p.nodes.flatMap((n) => n.hooks.flatMap((h) => h.writes))).size;
    const missing = p.inputs.filter((i) => !i.where).length;
    const profileChip = v.profiles.length
        ? `<button id="profile" title="Switch the project's profile">Profile: ${esc(v.profile ?? 'none')} ▾</button>`
        : '';
    const levelKeys = levels.map((l, k) => `<span class="key"><span class="sw" style="background:${levelColor(k, L)}"></span>${esc(l.label)}</span>`).join('');

    return `<!DOCTYPE html><html><head><meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-${nonce}';">
<style>
body{font-family:var(--vscode-font-family);color:var(--vscode-foreground);padding:8px 12px}
.bar{display:flex;gap:12px;align-items:center;margin-bottom:6px;flex-wrap:wrap}.muted{opacity:.7}.small{font-size:11px}
.key{display:inline-flex;align-items:center;gap:4px;font-size:11px}.sw{width:14px;height:3px;display:inline-block}
button{background:var(--vscode-button-secondaryBackground);color:var(--vscode-button-secondaryForeground);border:none;padding:4px 10px;border-radius:2px;cursor:pointer}
svg{font-size:12px}
.box{fill:none}.box.level{stroke-width:1.25;stroke-opacity:.7}.box.file,.box.called{stroke:var(--vscode-panel-border);fill:var(--vscode-sideBar-background,transparent)}
.box.called{stroke-dasharray:4 3}
.lvl{font-weight:600}.fname{font-weight:600;fill:var(--vscode-foreground);font-family:var(--vscode-editor-font-family)}.count{fill:var(--vscode-descriptionForeground);font-size:11px}
.fold text{fill:var(--vscode-descriptionForeground)}
.node rect{fill:var(--vscode-editor-background);stroke:var(--vscode-panel-border);stroke-width:1.25}
.node.ok rect{stroke:var(--vscode-testing-iconPassed);stroke-width:2}.node.ko rect{stroke:var(--vscode-testing-iconFailed);stroke-width:2}
[role=button]{cursor:pointer}[role=button]:focus{outline:1px solid var(--vscode-focusBorder)}.node:hover rect{fill:var(--vscode-list-hoverBackground)}
.boxtitle:hover text{text-decoration:underline}
.name{fill:var(--vscode-foreground);font-weight:600;font-family:var(--vscode-editor-font-family)}.caps{fill:var(--vscode-descriptionForeground);font-size:11px}.hooks{fill:var(--vscode-charts-green);font-size:11px}
.step text{fill:var(--vscode-foreground);font-family:var(--vscode-editor-font-family);font-size:11px}.step:hover text{text-decoration:underline}
.spine{stroke:var(--vscode-panel-border);stroke-dasharray:3 3}
.flow{fill:none;stroke-width:1.5}.edge:hover .flow{stroke-width:3}
.capture .flow{stroke:var(--vscode-charts-blue)}.capture .var{fill:var(--vscode-charts-blue)}
.hook .flow{stroke:var(--vscode-charts-green)}.hook .var{fill:var(--vscode-charts-green)}
.cookie .flow{stroke:var(--vscode-charts-orange);stroke-dasharray:5 3}.cookie .var{fill:var(--vscode-charts-orange)}
.call .flow{stroke:var(--vscode-descriptionForeground);stroke-dasharray:6 3}.call .var{fill:var(--vscode-descriptionForeground)}
.var{font-size:11px}
.chip rect{fill:var(--vscode-editor-background);stroke-width:1.25}.chip text{fill:var(--vscode-foreground);font-size:11px}.chip:hover rect{fill:var(--vscode-list-hoverBackground)}
.chip.missing rect{stroke:var(--vscode-editorWarning-foreground);stroke-dasharray:3 2}.chip.missing text{fill:var(--vscode-editorWarning-foreground)}
.in{fill:none;stroke-opacity:.55}.in.missing{stroke:var(--vscode-editorWarning-foreground)}
svg.focus [data-v]:not(.hl){opacity:.18}svg.focus .hl{opacity:1}svg.focus path.in.hl{stroke-opacity:1;stroke-width:2}
</style></head><body>
<div class="bar"><b>${plural(p.nodes.length, 'request')}</b>${profileChip}
<span class="key"><span class="sw" style="background:var(--vscode-charts-blue)"></span>${plural(kinds('capture'), 'capture')}</span>
<span class="key"><span class="sw" style="background:var(--vscode-charts-green)"></span>${plural(hookValues, 'hook value')}</span>
<span class="key"><span class="sw" style="background:var(--vscode-charts-orange)"></span>${plural(kinds('cookie'), 'cookie')}</span>
${called.length ? `<span class="key"><span class="sw" style="background:var(--vscode-descriptionForeground)"></span>${plural(called.length, 'called file')}</span>` : ''}
<span class="key muted">inputs:</span>${levelKeys}${missing ? `<span class="key" style="color:var(--vscode-editorWarning-foreground)">${missing} not defined</span>` : ''}
<button id="m">Copy as Mermaid</button></div>
${p.nodes.length === 0 ? '<p class="muted">No requests in this file.</p>' : `<svg id="g" viewBox="0 0 ${width} ${height}" width="${width}" style="max-width:100%;height:auto" role="img" aria-label="Pipeline of ${plural(p.nodes.length, 'request')}">
<defs>
<marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-panel-border)"/></marker>
<marker id="capture" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-charts-blue)"/></marker>
<marker id="hook" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-charts-green)"/></marker>
<marker id="cookie" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-charts-orange)"/></marker>
<marker id="call" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-descriptionForeground)"/></marker>
<marker id="i" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10z" fill="var(--vscode-charts-purple)"/></marker>
</defs>${parts.join('\n')}
${chips.join('\n')}
${later.join('\n')}</svg>`}
<script nonce="${nonce}">
const vscode = acquireVsCodeApi();
const svg = document.getElementById('g');
const open = (n) => vscode.postMessage({type:'open', file:n.dataset.file, line:n.dataset.line === undefined ? undefined : Number(n.dataset.line), folder:n.dataset.folder, cmd:n.dataset.cmd});
document.querySelectorAll('[data-file],[data-folder],[data-cmd]').forEach(n => {
  n.addEventListener('click', (ev) => { ev.stopPropagation(); open(n); });
  n.addEventListener('keydown', (ev) => { if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); open(n); } });
});
document.querySelectorAll('[data-toggle]').forEach(n => {
  const t = () => vscode.postMessage({type:'toggle', key:n.dataset.toggle});
  n.addEventListener('click', (ev) => { ev.stopPropagation(); t(); });
  n.addEventListener('keydown', (ev) => { if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); t(); } });
});
// Hover a value, an edge or a request: light up its lineage, dim the rest.
const all = svg ? [...svg.querySelectorAll('[data-v]')] : [];
const words = (n) => (n.dataset.v || '').split(' ').filter(Boolean);
all.forEach(n => {
  n.addEventListener('mouseenter', () => {
    const mine = new Set(words(n));
    if (!mine.size) return;
    svg.classList.add('focus');
    all.forEach(m => m.classList.toggle('hl', m === n || words(m).some(w => mine.has(w))));
  });
  n.addEventListener('mouseleave', () => { svg.classList.remove('focus'); all.forEach(m => m.classList.remove('hl')); });
});
document.getElementById('m').onclick = () => vscode.postMessage({type:'mermaid'});
const prof = document.getElementById('profile');
if (prof) prof.onclick = () => vscode.postMessage({type:'profile'});
</script></body></html>`;
}
