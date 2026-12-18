import * as assert from 'assert';
import * as path from 'path';
import { calledHelpers, runVars } from '../helpers';

describe('helper files called with hurl.run', () => {
    const ws = path.resolve('/ws');
    const orders = path.join(ws, 'orders');
    const files: Record<string, string> = {
        [path.join(orders, 'orders.hurl')]: '# @after loop.js\nGET {{bin}}/orders\n',
        [path.join(orders, 'item.hurl')]: 'GET {{bin}}/items/{{ id }}\n',
        [path.join(orders, 'login.hurl')]: 'POST {{bin}}/login\n',
        [path.join(orders, 'retry.hurl')]: '# @onError relogin.js\nGET {{bin}}/x\n',
        [path.join(orders, 'other.hurl')]: 'GET {{bin}}/other?page={{page}}\n',
        [path.join(orders, '.hurl', 'scripts', 'loop.js')]:
            'export async function after({ hurl }) {\n  for (const id of [1, 2]) hurl.run("item.hurl", { vars: { id }, key: id });\n  hurl.run("other.hurl", { vars: { unused: 1 } });\n}\n',
        // A workspace-level script: projects inherit it.
        [path.join(ws, '.hurl', 'scripts', 'relogin.js')]: 'export function onError({ hurl }) { hurl.run("login.hurl"); return "retry"; }\n'
    };
    const scan = { rootOf: () => orders, levelsOf: () => [ws], read: (f: string) => files[f] };
    const hurlFiles = Object.keys(files).filter((f) => f.endsWith('.hurl'));

    it('treats a file called with vars it reads as a helper, and names the caller', () => {
        const helpers = calledHelpers(hurlFiles, scan);
        assert.deepStrictEqual([...helpers.keys()], [path.join(orders, 'item.hurl')]);
        assert.deepStrictEqual(helpers.get(path.join(orders, 'item.hurl')), ['loop.js']);
    });

    it('keeps files called without vars, or with vars they do not read, as tests', () => {
        const helpers = calledHelpers(hurlFiles, scan);
        assert.ok(!helpers.has(path.join(orders, 'login.hurl')));
        assert.ok(!helpers.has(path.join(orders, 'other.hurl')));
    });

    it('reads the passed variable names', () => {
        assert.deepStrictEqual(runVars(', { vars: { a, "b": 1 }, key: a })'), ['a', 'b']);
        assert.deepStrictEqual(runVars(')\nother({ vars: { a } })'), []);
    });
});
