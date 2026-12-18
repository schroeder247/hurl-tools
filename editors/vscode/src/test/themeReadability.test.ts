import * as assert from 'assert';
import * as fs from 'fs';
import * as path from 'path';
import * as onig from 'vscode-oniguruma';
import * as tm from 'vscode-textmate';

/**
 * Readability of .hurl files across popular color themes.
 *
 * Themes, not the extension, pick colors: they color by scope (keyword, string, variable…).
 * So the grammar's job is to give each part of a request a scope that themes paint
 * differently from its neighbours. This test tokenizes a sample request under each theme,
 * resolves the color every part gets, and checks that the pairs a reader must tell apart
 * (a header's name from its value, a {{variable}} from the text around it, a query from its
 * predicate…) really differ. See syntaxes/README.md for the scheme and how it was chosen.
 *
 * HURL_COLOR_REPORT=1 prints the per-theme table.
 */

const root = path.resolve(__dirname, '../../');
const themesDir = path.join(root, 'node_modules/tm-themes/themes');
const fixtures = path.join(root, 'src/test/fixtures/themes');

/** [label, file]. Built-in VS Code themes that tm-themes lacks are fixtures (MIT, flattened). */
const THEMES: [string, string][] = [
    ['Dark Modern / Dark+', `${themesDir}/dark-plus.json`],
    ['Light Modern / Light+', `${themesDir}/light-plus.json`],
    ['Dark 2026', `${fixtures}/2026-dark.json`],
    ['Light 2026', `${fixtures}/2026-light.json`],
    ['Dark High Contrast', `${fixtures}/hc_black.json`],
    ['Light High Contrast', `${fixtures}/hc_light.json`],
    ['Monokai', `${themesDir}/monokai.json`],
    ['Solarized Dark', `${themesDir}/solarized-dark.json`],
    ['Solarized Light', `${themesDir}/solarized-light.json`],
    ['One Dark Pro', `${themesDir}/one-dark-pro.json`],
    ['Dracula', `${themesDir}/dracula.json`],
    ['GitHub Dark', `${themesDir}/github-dark-default.json`],
    ['GitHub Light', `${themesDir}/github-light-default.json`],
    ['GitHub Dark High Contrast', `${themesDir}/github-dark-high-contrast.json`],
    ['GitHub Light High Contrast', `${themesDir}/github-light-high-contrast.json`],
    ['Catppuccin Mocha', `${themesDir}/catppuccin-mocha.json`],
    ['Catppuccin Latte', `${themesDir}/catppuccin-latte.json`],
    ['Tokyo Night', `${themesDir}/tokyo-night.json`],
    ['Nord', `${themesDir}/nord.json`],
    ['Night Owl', `${themesDir}/night-owl.json`],
    ['Gruvbox Dark', `${themesDir}/gruvbox-dark-medium.json`],
    ['Material', `${themesDir}/material-theme.json`],
    ['Ayu Dark', `${themesDir}/ayu-dark.json`],
    ['Rosé Pine', `${themesDir}/rose-pine.json`],
];

const SAMPLE = [
    '# Log in and fetch the profile', // 0
    'POST https://{{host}}/api/login?lang=en', // 1
    'Content-Type: application/json', // 2
    'Authorization: Bearer {{token}}', // 3
    '[Query]', // 4
    'page: 2', // 5
    'sort: name', // 6
    '[Options]', // 7
    'insecure: true', // 8
    '{', // 9
    '  "user": "bob",', // 10
    '  "age": 42', // 11
    '}', // 12
    'HTTP 200', // 13
    '[Captures]', // 14
    'user_id: jsonpath "$.id"', // 15
    '[Asserts]', // 16
    'header "Content-Type" contains "json"', // 17
    'jsonpath "$.items" jsonpath "$[0]" count == 3', // 18
].join('\n');

/** Each part of a request: [line, text it starts with]. */
const PARTS: Record<string, [number, string]> = {
    comment: [0, 'Log in'],
    method: [1, 'POST'],
    url: [1, 'https://'],
    braces: [1, '{{'],
    variable: [1, 'host'],
    headerName: [2, 'Content-Type'],
    headerValue: [2, 'application/json'],
    section: [4, 'Query'],
    paramKey: [5, 'page'],
    paramValue: [6, 'name'],
    optionName: [8, 'insecure'],
    jsonKey: [10, '"user"'],
    jsonString: [10, '"bob"'],
    number: [11, '42'],
    http: [13, 'HTTP'],
    status: [13, '200'],
    captureName: [15, 'user_id'],
    query: [15, 'jsonpath'],
    queryArg: [15, '"$.id"'],
    predicate: [17, 'contains'],
    filter: [18, 'count'],
};

/**
 * Pairs a reader must tell apart, and how much each matters. `everywhere` pairs must differ
 * in every theme listed above except the ones named in KNOWN_LIMITS.
 */
const PAIRS: { a: string; b: string; weight: number; everywhere?: boolean; why: string }[] = [
    { a: 'headerName', b: 'headerValue', weight: 3, everywhere: true, why: 'header name vs its value' },
    { a: 'paramKey', b: 'paramValue', weight: 3, everywhere: true, why: 'query/form key vs its value' },
{ a: 'variable', b: 'headerValue', weight: 3, why: '{{variable}} inside a value' },
    { a: 'variable', b: 'url', weight: 3, why: '{{variable}} inside the URL' },
    { a: 'braces', b: 'headerValue', weight: 2, why: '{{ }} inside a value' },
    { a: 'braces', b: 'url', weight: 2, why: '{{ }} inside the URL' },
    { a: 'method', b: 'url', weight: 3, everywhere: true, why: 'method vs URL' },
    { a: 'query', b: 'predicate', weight: 3, everywhere: true, why: 'assert query vs predicate' },
    { a: 'query', b: 'queryArg', weight: 2, why: 'query vs its argument' },
    { a: 'predicate', b: 'queryArg', weight: 2, why: 'predicate vs expected value' },
        { a: 'section', b: 'headerName', weight: 2, why: 'section vs header name' },
    { a: 'section', b: 'paramKey', weight: 2, why: 'section vs key' },
    { a: 'captureName', b: 'query', weight: 2, why: 'capture name vs query' },
    { a: 'jsonKey', b: 'jsonString', weight: 2, why: 'JSON key vs value' },
    { a: 'optionName', b: 'headerValue', weight: 2, why: 'option name vs value' },
    { a: 'comment', b: 'headerValue', weight: 2, everywhere: true, why: 'comment vs value' },
    { a: 'filter', b: 'predicate', weight: 1, why: 'filter vs predicate' },
    { a: 'number', b: 'headerValue', weight: 1, why: 'number vs string' },
    { a: 'status', b: 'http', weight: 1, why: 'status vs HTTP' },
    { a: 'variable', b: 'headerName', weight: 1, why: 'variable vs header name' },
    { a: 'variable', b: 'paramKey', weight: 1, why: 'variable vs key' },
    { a: 'method', b: 'section', weight: 1, why: 'method vs section' },
];

/**
 * Themes whose palette has too few colors for a pair: no scope choice separates them.
 * None today; Light High Contrast's keys and strings were the last ones.
 */
const KNOWN_LIMITS: Record<string, string[]> = {};

/** Minimum share of weighted pairs told apart, over all themes. Measured: 94.8%. Calmer palettes trade a little separation for fewer colors. */
const MIN_SCORE = 0.93;
/** Most distinct text colors one request may use (comment and plain text included). */
const MAX_COLORS = 10;
/** CIEDE2000 distance from the plain text color at which a part reads as colored. */
const SALIENT = 15;
/** CIEDE2000 distance at which two text colors read as different at a glance. */
const DISTINCT = 10;

interface Theme {
    name: string;
    fg: string;
    bg: string;
    settings: tm.IRawTheme['settings'][number][];
}

function loadTheme(file: string): Theme {
    const j = JSON.parse(fs.readFileSync(file, 'utf8'));
    const light = /light/i.test(j.type ?? '');
    const fg = j.fg ?? j.colors?.['editor.foreground'] ?? (light ? '#000000' : '#D4D4D4');
    const bg = j.bg ?? j.colors?.['editor.background'] ?? (light ? '#FFFFFF' : '#1E1E1E');
    const rules = (j.tokenColors ?? j.settings ?? []).filter((r: tm.IRawTheme['settings'][number]) => r.settings);
    return { name: j.name, fg, bg, settings: [{ settings: { foreground: fg, background: bg } }, ...rules] };
}

let onigLib: Promise<tm.IOnigLib>;
const grammarJson = fs.readFileSync(path.join(root, 'syntaxes/hurl.tmLanguage.json'), 'utf8');

before(async () => {
    const wasm = fs.readFileSync(require.resolve('vscode-oniguruma/release/onig.wasm'));
    try {
        await onig.loadWASM(wasm.buffer.slice(wasm.byteOffset, wasm.byteOffset + wasm.byteLength) as ArrayBuffer);
    } catch {
        // Already loaded by another test file.
    }
    onigLib = Promise.resolve({
        createOnigScanner: (s: string[]) => new onig.OnigScanner(s),
        createOnigString: (s: string) => new onig.OnigString(s),
    });
});

interface Painted {
    fg: string;
    fontStyle: number;
    scope: string;
}

/** The color and font style each part of SAMPLE gets in a theme. */
async function paint(theme: Theme): Promise<Record<string, Painted>> {
    const registry = new tm.Registry({ onigLib, loadGrammar: async () => tm.parseRawGrammar(grammarJson, 'hurl.tmLanguage.json') });
    registry.setTheme({ name: theme.name, settings: theme.settings });
    const grammar = (await registry.loadGrammar('source.hurl'))!;
    const colors = registry.getColorMap();
    let stack = tm.INITIAL;
    const lines = SAMPLE.split('\n').map((line) => {
        const scopes = grammar.tokenizeLine(line, stack);
        const r = grammar.tokenizeLine2(line, stack);
        stack = r.ruleStack;
        return { line, scopes: scopes.tokens, binary: r.tokens };
    });
    const out: Record<string, Painted> = {};
    for (const [part, [n, text]] of Object.entries(PARTS)) {
        const { line, scopes, binary } = lines[n];
        const at = line.indexOf(text);
        assert.ok(at >= 0, `${part}: ${text} not on line ${n}`);
        let meta = binary[1];
        for (let i = 0; i < binary.length; i += 2) {
            if (binary[i] <= at) {
                meta = binary[i + 1];
            }
        }
        const tok = scopes.find((t) => t.startIndex <= at && at < t.endIndex)!;
        out[part] = {
            fg: colors[(meta >>> 15) & 0x1ff].slice(0, 7),
            fontStyle: (meta >>> 11) & 0xf,
            scope: tok.scopes[tok.scopes.length - 1],
        };
    }
    return out;
}

// --- color science -------------------------------------------------------------------------

function rgb(hex: string): number[] {
    let h = hex.replace('#', '');
    if (h.length === 3) {
        h = [...h].map((c) => c + c).join('');
    }
    return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16));
}
const linear = (c: number) => ((c /= 255) <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
function luminance(hex: string): number {
    const [r, g, b] = rgb(hex).map(linear);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
export function contrast(a: string, b: string): number {
    const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
    return (x + 0.05) / (y + 0.05);
}
function lab(hex: string): number[] {
    const [r, g, b] = rgb(hex).map(linear);
    const f = (t: number) => (t > 0.008856 ? Math.cbrt(t) : 7.787 * t + 16 / 116);
    const x = f((r * 0.4124 + g * 0.3576 + b * 0.1805) / 0.95047);
    const y = f(r * 0.2126 + g * 0.7152 + b * 0.0722);
    const z = f((r * 0.0193 + g * 0.1192 + b * 0.9505) / 1.08883);
    return [116 * y - 16, 500 * (x - y), 200 * (y - z)];
}
/** CIEDE2000 color difference. */
export function deltaE(h1: string, h2: string): number {
    const [L1, a1, b1] = lab(h1);
    const [L2, a2, b2] = lab(h2);
    const rad = Math.PI / 180;
    const Cb = (Math.hypot(a1, b1) + Math.hypot(a2, b2)) / 2;
    const G = 0.5 * (1 - Math.sqrt(Cb ** 7 / (Cb ** 7 + 25 ** 7)));
    const a1p = a1 * (1 + G);
    const a2p = a2 * (1 + G);
    const C1 = Math.hypot(a1p, b1);
    const C2 = Math.hypot(a2p, b2);
    const hue = (b: number, a: number) => {
        const v = Math.atan2(b, a) / rad;
        return v < 0 ? v + 360 : v;
    };
    const h1p = hue(b1, a1p);
    const h2p = hue(b2, a2p);
    let dh = h2p - h1p;
    if (C1 * C2 === 0) {
        dh = 0;
    } else if (dh > 180) {
        dh -= 360;
    } else if (dh < -180) {
        dh += 360;
    }
    const dL = L2 - L1;
    const dC = C2 - C1;
    const dH = 2 * Math.sqrt(C1 * C2) * Math.sin((dh * rad) / 2);
    const Lb = (L1 + L2) / 2;
    const Cbp = (C1 + C2) / 2;
    let hb = h1p + h2p;
    if (C1 * C2 !== 0) {
        hb = Math.abs(h1p - h2p) > 180 ? (h1p + h2p + (h1p + h2p < 360 ? 360 : -360)) / 2 : (h1p + h2p) / 2;
    }
    const T = 1 - 0.17 * Math.cos((hb - 30) * rad) + 0.24 * Math.cos(2 * hb * rad) + 0.32 * Math.cos((3 * hb + 6) * rad) - 0.2 * Math.cos((4 * hb - 63) * rad);
    const dT = 30 * Math.exp(-(((hb - 275) / 25) ** 2));
    const RC = 2 * Math.sqrt(Cbp ** 7 / (Cbp ** 7 + 25 ** 7));
    const SL = 1 + (0.015 * (Lb - 50) ** 2) / Math.sqrt(20 + (Lb - 50) ** 2);
    const SC = 1 + 0.045 * Cbp;
    const SH = 1 + 0.015 * Cbp * T;
    const RT = -Math.sin(2 * dT * rad) * RC;
    return Math.sqrt((dL / SL) ** 2 + (dC / SC) ** 2 + (dH / SH) ** 2 + RT * (dC / SC) * (dH / SH));
}

/** Two parts read as different: their colors are far enough apart, or one is bold/italic and the other not. */
function distinct(a: Painted, b: Painted): boolean {
    return deltaE(a.fg, b.fg) >= DISTINCT || ((a.fontStyle ^ b.fontStyle) & 3) !== 0;
}

// --- tests ---------------------------------------------------------------------------------

describe('Hurl colors across themes', () => {
    const painted: Record<string, Record<string, Painted>> = {};
    const themes = new Map<string, Theme>();

    before(async () => {
        for (const [label, file] of THEMES) {
            const t = loadTheme(file);
            themes.set(label, t);
            painted[label] = await paint(t);
        }
    });

    it('the color math agrees with known values', () => {
        assert.ok(Math.abs(contrast('#000000', '#FFFFFF') - 21) < 1e-9);
        assert.strictEqual(deltaE('#123456', '#123456'), 0);
        // Pure red vs pure green is about 86 in CIEDE2000; near-identical blues are tiny.
        assert.ok(Math.abs(deltaE('#FF0000', '#00FF00') - 86.6) < 1, String(deltaE('#FF0000', '#00FF00')));
        assert.ok(deltaE('#0F4A85', '#0F4A86') < 1);
        assert.ok(Math.abs(deltaE('#000000', '#FFFFFF') - 100) < 0.1);
    });

    it('every part of a request has its own scope', () => {
        const p = painted['Dark Modern / Dark+'];
        const scopes = Object.fromEntries(Object.entries(p).map(([k, v]) => [k, v.scope]));
        assert.match(scopes.method, /^keyword\.other\.method/);
        assert.match(scopes.url, /^entity\.name\.url/);
        assert.match(scopes.braces, /^punctuation\.section\.embedded\.begin/);
        assert.match(scopes.variable, /^variable\.other\.constant\.template/);
        assert.match(scopes.headerName, /^variable\.parameter\.header/);
        assert.match(scopes.headerValue, /^string\.unquoted\.header-value/);
        assert.match(scopes.section, /^keyword\.control\.section/);
        assert.match(scopes.paramKey, /^variable\.parameter\.key/);
        assert.match(scopes.paramValue, /^string\.unquoted\.value/);
        assert.match(scopes.optionName, /^variable\.parameter\.option/);
        assert.match(scopes.captureName, /^variable\.parameter\.capture/);
        assert.match(scopes.query, /^entity\.name\.type\.query/);
        assert.match(scopes.filter, /^entity\.name\.type\.filter/);
        assert.match(scopes.predicate, /^keyword\.operator\.predicate/);
    });

    it('a query word after the query is a filter', () => {
        const line = SAMPLE.split('\n')[18];
        // Second `jsonpath` on the line: tokenize and check its scope.
        return (async () => {
            const registry = new tm.Registry({ onigLib, loadGrammar: async () => tm.parseRawGrammar(grammarJson, 'g.json') });
            const g = (await registry.loadGrammar('source.hurl'))!;
            let stack = tm.INITIAL;
            for (const l of SAMPLE.split('\n').slice(0, 18)) {
                stack = g.tokenizeLine(l, stack).ruleStack;
            }
            const toks = g.tokenizeLine(line, stack).tokens;
            const second = line.indexOf('jsonpath', 1);
            const t = toks.find((x) => x.startIndex === second)!;
            assert.match(t.scopes[t.scopes.length - 1], /entity\.name\.type\.filter/);
            const first = toks.find((x) => x.startIndex === 0)!;
            assert.match(first.scopes[first.scopes.length - 1], /entity\.name\.type\.query/);
        })();
    });

    it('the must-read pairs differ in every theme', () => {
        const failures: string[] = [];
        for (const [label] of THEMES) {
            for (const pair of PAIRS.filter((p) => p.everywhere)) {
                if (KNOWN_LIMITS[label]?.includes(pair.why)) {
                    continue;
                }
                const a = painted[label][pair.a];
                const b = painted[label][pair.b];
                if (!distinct(a, b)) {
                    failures.push(`${label}: ${pair.why} (${a.fg} vs ${b.fg})`);
                }
            }
        }
        assert.deepStrictEqual(failures, []);
    });

    it('the known limits are still limits', () => {
        // When a theme fixes its palette, drop it from KNOWN_LIMITS.
        for (const [label, whys] of Object.entries(KNOWN_LIMITS)) {
            for (const why of whys) {
                const pair = PAIRS.find((p) => p.why === why)!;
                assert.ok(!distinct(painted[label][pair.a], painted[label][pair.b]), `${label}: ${why} now differs`);
            }
        }
    });

    it(`tells apart at least ${MIN_SCORE * 100}% of what a reader compares, over all themes`, () => {
        let score = 0;
        let max = 0;
        const rows: string[] = [];
        for (const [label] of THEMES) {
            let s = 0;
            let m = 0;
            const misses: string[] = [];
            for (const pair of PAIRS) {
                m += pair.weight;
                if (distinct(painted[label][pair.a], painted[label][pair.b])) {
                    s += pair.weight;
                } else {
                    misses.push(pair.why);
                }
            }
            score += s;
            max += m;
            rows.push(`${label.padEnd(28)} ${String(Math.round((100 * s) / m)).padStart(3)}%  ${misses.join('; ')}`);
        }
        if (process.env.HURL_COLOR_REPORT) {
            console.log(rows.join('\n'));
            console.log(`OVERALL ${((100 * score) / max).toFixed(1)}%`);
        }
        assert.ok(score / max >= MIN_SCORE, `${((100 * score) / max).toFixed(1)}%\n${rows.join('\n')}`);
    });

    it('stays calm: every key shares one color, every value another, and few colors in all', () => {
        const failures: string[] = [];
        for (const [label] of THEMES) {
            const p = painted[label];
            const same = (parts: string[]) => parts.every((x) => p[x].fg === p[parts[0]].fg);
            if (!same(['headerName', 'paramKey', 'optionName', 'captureName'])) {
                failures.push(`${label}: keys differ`);
            }
            if (!same(['headerValue', 'paramValue'])) {
                failures.push(`${label}: values differ`);
            }
            if (!same(['method', 'http'])) {
                failures.push(`${label}: method and HTTP differ`);
            }
            const colors = new Set(Object.values(p).map((x) => x.fg.toLowerCase()));
            if (colors.size > MAX_COLORS) {
                failures.push(`${label}: ${colors.size} colors`);
            }
        }
        assert.deepStrictEqual(failures, []);
    });

    it('colors on assert lines stand out from plain text in VS Code\'s own themes', () => {
        // A pale yellow query on a light gray foreground reads as uncolored.
        const failures: string[] = [];
        for (const [label] of THEMES.slice(0, 6)) {
            const fg = themes.get(label)!.fg;
            for (const part of ['query', 'filter', 'headerName', 'headerValue', 'section', 'method']) {
                const d = deltaE(painted[label][part].fg, fg);
                // Queries carry an assert line, so they get a higher bar (pale yellow on
                // light gray, 17, read as plain text in review).
                if (d < (part === 'query' || part === 'filter' ? 20 : SALIENT)) {
                    failures.push(`${label}: ${part} ${painted[label][part].fg} is ${d.toFixed(1)} from text ${fg}`);
                }
            }
        }
        assert.deepStrictEqual(failures, []);
    });

    it('semantic tokens fall back to the grammar\'s own scopes', () => {
        const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
        const types = new Set((pkg.contributes.semanticTokenTypes as { id: string; superType?: string }[]).map((t) => t.id));
        for (const t of pkg.contributes.semanticTokenTypes) {
            // A super type would let a theme's rule for it (function, variable…) override the
            // measured palette.
            assert.strictEqual(t.superType, undefined, t.id);
        }
        const mapping = pkg.contributes.semanticTokenScopes.find((s: { language: string }) => s.language === 'hurl').scopes as Record<string, string[]>;
        for (const [selector, scopes] of Object.entries(mapping)) {
            assert.ok(types.has(selector.split('.')[0]), selector);
            for (const scope of scopes) {
                assert.ok(grammarJson.includes(`"${scope}"`), `${selector} → ${scope} is not a scope of the grammar`);
            }
        }
        for (const t of types) {
            assert.ok(mapping[t], `no fallback scope for ${t}`);
        }
        // The LSP's legend lists the same types, in its own order.
        const rs = fs.readFileSync(path.resolve(root, '../../hurl-lsp/src/semantic.rs'), 'utf8');
        for (const t of types) {
            assert.ok(rs.includes(`"${t}"`), `${t} not in the LSP legend`);
        }
    });
});
