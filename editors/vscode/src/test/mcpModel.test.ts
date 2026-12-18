import * as assert from 'assert';
import * as path from 'path';
import { mcpCommand, mcpServerSpecs } from '../mcpModel';

const config = (values: Record<string, string>) => ({ get: <T>(k: string) => values[k] as unknown as T });

describe('MCP server registration', () => {
    it('uses hurl.server.path, then the bundled binary, then PATH', () => {
        assert.strictEqual(mcpCommand('/ext', config({ 'server.path': ' /opt/hurl-tools ' })), '/opt/hurl-tools');
        const bundled = path.join('/ext', 'bin', `hurl-tools${process.platform === 'win32' ? '.exe' : ''}`);
        assert.strictEqual(mcpCommand('/ext', config({}), (p) => p === bundled), bundled);
        assert.match(mcpCommand('/ext', config({}), () => false), /^hurl-tools(\.exe)?$/);
    });

    it('starts one server per folder, serving only that folder', () => {
        assert.deepStrictEqual(mcpServerSpecs([{ name: 'api', fsPath: '/w/api' }], 'ht'), [
            { label: 'Hurl', command: 'ht', args: ['mcp', '--root', '/w/api'], cwd: '/w/api' }
        ]);
        const two = mcpServerSpecs(
            [
                { name: 'api', fsPath: '/w/api' },
                { name: 'web', fsPath: '/w/web' }
            ],
            'ht'
        );
        assert.deepStrictEqual(two.map((s) => s.label), ['Hurl (api)', 'Hurl (web)']);
    });
});
