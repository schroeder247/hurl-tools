import * as assert from 'assert';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { dataFlowToMermaid } from '../dataFlow';
import { pipelineFlow, runVars, variableSources } from '../pipelineModel';
import { renderGroupedPipeline } from '../pipelineRender';

/** ws (.git, .hurl) → apis/pets (.hurl), with a helper file and a hook that loops over it. */
function fixture(): { root: string; pets: string; file: string } {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-pipe-'));
    const w = (rel: string, text: string) => {
        fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
        fs.writeFileSync(path.join(root, rel), text);
    };
    fs.mkdirSync(path.join(root, '.git'));
    w('.hurl/.env', 'host=http://ws\nregion=eu\n');
    w('.hurl/settings.json', '{\n  "variables": { "inline": { "tenant": "acme" } },\n  "profiles": { "dev": { "variables": { "host": "http://dev" } } }\n}\n');
    w('apis/pets/.hurl/.env', 'token=pets\nregion=us\n');
    w('apis/pets/.hurl/settings.json', '{ "requiredSecrets": ["api_key"] }\n');
    w('apis/pets/.hurl/scripts/each.js', 'export async function after({ hurl }) {\n  for (const id of [1, 2]) {\n    await hurl.run("_item.hurl", { vars: { id } });\n  }\n}\n');
    w('apis/pets/_item.hurl', 'GET {{host}}/pets/{{id}}\nHTTP 200\n');
    const file = path.join(root, 'apis/pets/pets.hurl');
    w('apis/pets/pets.hurl', '# @after each.js\nGET {{host}}/pets?region={{region}}&t={{tenant}}\nAuthorization: {{token}} {{api_key}}\nHTTP 200\n');
    return { root, pets: path.join(root, 'apis', 'pets'), file };
}

describe('grouped pipeline', () => {
    it('reads the variables a hurl.run call passes', () => {
        assert.deepStrictEqual(runVars(', { vars: { id, "name": n, count: 2 }, key: id })'), ['id', 'name', 'count']);
        assert.deepStrictEqual(runVars(')'), []);
    });

    it('takes captured values from runs with the selected profile only', () => {
        const { pets } = fixture();
        fs.writeFileSync(path.join(pets, '.hurl/.env.cache'), 'order=1\n');
        fs.writeFileSync(path.join(pets, '.hurl/.env.cache.dev'), 'session=1\n');
        assert.strictEqual(variableSources(pets, undefined, {})('order')?.source, '.env.cache');
        assert.strictEqual(variableSources(pets, undefined, {})('session'), undefined);
        assert.strictEqual(variableSources(pets, 'dev', {})('session')?.source, '.env.cache.dev');
        assert.strictEqual(variableSources(pets, 'dev', {})('order'), undefined);
    });

    it('tells which workspace level and profile each input comes from', () => {
        const { root, pets } = fixture();
        const env = {};
        const plain = variableSources(pets, undefined, env);
        assert.deepStrictEqual([plain('host')?.source, plain('host')?.level], ['.env', 0]);
        assert.deepStrictEqual([plain('region')?.source, plain('region')?.level, plain('region')?.alsoIn], ['.env', 1, [path.basename(root)]], 'the nearest level wins');
        assert.deepStrictEqual([plain('tenant')?.source, plain('tenant')?.level], ['settings', 0]);
        assert.deepStrictEqual([plain('api_key')?.source, plain('api_key')?.level], ['secret', 1]);
        const dev = variableSources(pets, 'dev', env);
        assert.strictEqual(dev('host')?.source, 'profile dev', 'the active profile wins over .env');
        assert.strictEqual(dev('host')?.line, 2);
        fs.rmSync(root, { recursive: true, force: true });
    });

    it('draws levels as nested boxes, called files beside the file, and makes everything clickable', () => {
        const { root, pets, file } = fixture();
        const flow = pipelineFlow(fs.readFileSync(file, 'utf8'), file, pets, 'dev');
        assert.deepStrictEqual(flow.levels!.map((l) => l.kind), ['workspace', 'project']);
        assert.strictEqual(flow.called!.length, 1);
        const call = flow.called![0];
        assert.strictEqual(call.file, path.join(pets, '_item.hurl'));
        assert.deepStrictEqual(call.steps.map((s) => s.label), ['GET /pets/{{id}}']);
        assert.deepStrictEqual([call.callers[0].loop, call.callers[0].scriptLine], [true, 2]);

        const html = renderGroupedPipeline(flow, {
            file, fileLabel: 'pets.hurl', profile: 'dev', profiles: ['dev'], state: new Map(), expanded: new Set([root, pets, 'run:_item.hurl']),
            hasSettings: (d) => fs.existsSync(path.join(d, '.hurl', 'settings.json'))
        }, 'n');
        assert.match(html, /Workspace [^<]*<\/text>/);
        assert.match(html, /Project pets · dev/);
        assert.match(html, /class="trunk"/, 'sources run down one trunk per level');
        assert.match(html, /Profile: dev ▾/);
        assert.match(html, /_item\.hurl ↻/, 'a loop is marked');
        assert.ok(html.includes(`data-file="${call.callers[0].scriptFile}" data-line="2"`), 'the call edge opens the hurl.run line');
        assert.ok(html.includes(`data-file="${path.join(pets, '_item.hurl')}" data-line="0"`), 'a called step opens its line');
        assert.match(html, /data-cmd="hurl.variables.focus"/, 'a secret opens the Variables view');
        assert.match(html, /webviewSection&quot;:&quot;pipelineItem/, 'items have a right-click menu');
        assert.match(html, /host · profile dev/);
        for (const [, script] of html.matchAll(/<script[^>]*>([\s\S]*?)<\/script>/g)) {
            assert.doesNotThrow(() => new Function(script), 'the webview script parses');
        }

        const folded = renderGroupedPipeline(flow, {
            file, fileLabel: 'pets.hurl', profiles: [], state: new Map(), expanded: new Set(), hasSettings: () => false
        }, 'n');
        assert.doesNotMatch(folded, /host · profile dev/, 'levels start folded, as a count');
        assert.match(folded, /2 values ▸/);
        assert.match(folded, new RegExp(`data-folder="${root.replace(/[\\^$.*+?()[\]{}|]/g, '\\$&')}/\\.hurl"`), 'a level without settings reveals its .hurl folder');

        // The helper file alone: `id` comes from the caller's hurl.run vars.
        const item = path.join(pets, '_item.hurl');
        const alone = pipelineFlow(fs.readFileSync(item, 'utf8'), item, pets);
        const id = alone.inputs.find((i) => i.name === 'id');
        assert.strictEqual(id?.where?.source, 'from pets.hurl (hurl.run)');
        assert.strictEqual(id?.where?.line, 2);

        const m = dataFlowToMermaid(flow, 'pets.hurl');
        assert.match(m, /subgraph lvl0\["workspace /);
        assert.match(m, /subgraph lvl1\["project pets"\]/);
        assert.match(m, /subgraph file\["pets.hurl"\]/);
        assert.match(m, /e1 -\. "@after hurl.run \(loop\)" \.-> run__item_hurl/);
        fs.rmSync(root, { recursive: true, force: true });
    });
});
