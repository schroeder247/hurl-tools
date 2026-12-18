import * as assert from 'assert';
import { buildDataFlow, dataFlowToMermaid, scriptUse } from '../dataFlow';

const FILE = [
    '# @before sign.js',
    'POST {{host}}/login',
    '[Cookies]',
    'theme: dark',
    'HTTP 200',
    '[Captures]',
    'token: jsonpath "$.token"',
    '',
    'GET {{host}}/me',
    'Authorization: Bearer {{token}}',
    'X-Sig: {{signature}}',
    'HTTP 200',
    '',
    'GET {{host}}/orders',
    'X-Tenant: {{tenant}}',
    'HTTP 200',
    ''
].join('\n');

const SIGN = 'export function before({ vars, steps }) { vars.set("signature", sign(vars.get("secret"))); steps.login; }';

describe('data flow', () => {
    it('reads what hook scripts set and read', () => {
        assert.deepStrictEqual(scriptUse(SIGN), { writes: ['signature'], reads: ['secret', 'steps.login'], runs: [], cookies: [], persists: [] });
    });

    it('counts project.variables writes, vars.persist and hurl.run calls', () => {
        const use = scriptUse('export async function after({ project, vars, hurl }) { project.variables.token = "x"; vars.persist("id", 1); if (project.variables.host == "a") {} await hurl.run("lib/_login.hurl", { vars: {} }); }');
        assert.deepStrictEqual(use, { writes: ['id', 'token'], reads: ['host'], runs: ['lib/_login.hurl'], cookies: [], persists: ['id'] });
    });

    it('links captures, hook values and cookies between requests, and says where inputs live', () => {
        const flow = buildDataFlow(
            FILE,
            (name) => (name === 'sign.js' ? SIGN : undefined),
            (v) => (v === 'host' ? { source: '.env', file: '/p/.hurl/.env', line: 0 } : v === 'secret' ? { source: 'secret' } : undefined),
            (line1) => line1 === 2
                ? { calls: [{ request: { headers: [] }, response: { headers: [{ name: 'Set-Cookie', value: 'session=abc; Path=/' }] } }], captures: [{ name: 'token', value: 'xyz' }] }
                : line1 === 9
                    ? { calls: [{ request: { headers: [{ name: 'Cookie', value: 'session=abc; theme=dark' }] }, response: { headers: [] } }], captures: [] }
                    : undefined
        );
        const edges = flow.edges.map((e) => `${e.from}->${e.to} ${e.kind} ${e.variable}${e.line !== undefined ? `@${e.line}` : ''}`);
        assert.deepStrictEqual(edges, [
            '1->2 capture token@6',
            '1->2 hook signature@0',
            '1->2 cookie session'
        ]);
        const inputs = Object.fromEntries(flow.inputs.map((i) => [i.name, `${i.usedBy.join(',')} ${i.where?.source ?? 'not defined'}`]));
        assert.deepStrictEqual(inputs, { secret: '1 secret', host: '1,2,3 .env', tenant: '3 not defined' });
        const login = flow.nodes[0];
        assert.deepStrictEqual(login.cookiesSent, ['theme']);
        assert.deepStrictEqual(login.cookiesSet, ['session']);
        assert.deepStrictEqual(login.values, { token: 'xyz' });
        assert.deepStrictEqual(login.hooks.map((h) => `${h.phase} ${h.script}`), ['before sign.js']);
        assert.deepStrictEqual(flow.nodes[1].cookiesSent.sort(), ['session', 'theme']);
    });

    it('exports Mermaid with one style per kind of link', () => {
        const flow = buildDataFlow(FILE, (n) => (n === 'sign.js' ? SIGN : undefined));
        const m = dataFlowToMermaid(flow);
        assert.match(m, /e1 -- "token" --> e2/);
        assert.match(m, /e1 == "signature" ==> e2/);
        assert.match(m, /in_tenant\(\["tenant · not defined"\]\)/);
        const called = dataFlowToMermaid(buildDataFlow('# @after go.js\nGET http://x\n', () => 'hurl.run("_login.hurl")'));
        assert.match(called, /run__login_hurl\[\["_login.hurl"\]\]/);
        assert.match(called, /e1 -. "@after hurl.run" .-> run__login_hurl/);
    });
});

/**
 * Fixtures shared with the Rust port (hurl-runner/src/dataflow.rs): both must produce the
 * same `*.expected.json`, so the pipeline view and `hurl-tools mcp` agree. Set
 * UPDATE_DATAFLOW_FIXTURES=1 to rewrite them from this implementation.
 */
describe('data flow fixtures shared with Rust', () => {
    // eslint-disable-next-line @typescript-eslint/no-require-imports
    const fs = require('fs') as typeof import('fs');
    // eslint-disable-next-line @typescript-eslint/no-require-imports
    const path = require('path') as typeof import('path');
    const dir = path.join(__dirname, '../../src/test/fixtures/dataflow');
    for (const name of fs.readdirSync(dir).filter((n) => n.endsWith('.hurl'))) {
        it(name, () => {
            const base = path.join(dir, name.replace(/\.hurl$/, ''));
            const text = fs.readFileSync(path.join(dir, name), 'utf8');
            const results = fs.existsSync(`${base}.results.json`) ? JSON.parse(fs.readFileSync(`${base}.results.json`, 'utf8')) : {};
            const flow = buildDataFlow(
                text,
                (s) => (fs.existsSync(path.join(dir, 'scripts', s)) ? fs.readFileSync(path.join(dir, 'scripts', s), 'utf8') : undefined),
                () => undefined,
                (line) => results[String(line)]
            );
            const actual = JSON.parse(JSON.stringify(flow));
            if (process.env.UPDATE_DATAFLOW_FIXTURES) {
                fs.writeFileSync(`${base}.expected.json`, JSON.stringify(actual, null, 2) + '\n');
            }
            assert.deepStrictEqual(actual, JSON.parse(fs.readFileSync(`${base}.expected.json`, 'utf8')));
        });
    }
});
