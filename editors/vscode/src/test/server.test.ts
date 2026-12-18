import * as assert from 'assert';
import * as path from 'path';
import { bundledBinaryPath, resolveTool, terminalPathDir } from '../server';

type Settings = Record<string, string | undefined>;
const config = (s: Settings) => ({ get: <T>(key: string) => s[key] as unknown as T | undefined });
const EXT = '/ext';
const exe = process.platform === 'win32' ? '.exe' : '';

describe('resolveTool', () => {
    it('prefers hurl.server.path and passes the mode', () => {
        const t = resolveTool('lsp', EXT, config({ 'server.path': '/opt/hurl-tools' }), () => true);
        assert.deepStrictEqual([t.command, t.args, t.source], ['/opt/hurl-tools', ['lsp'], 'setting']);
    });

    it('honours a legacy per-tool path with no mode argument', () => {
        const t = resolveTool('dap', EXT, config({ 'dap.path': '/usr/bin/my-dap' }), () => true);
        assert.deepStrictEqual([t.command, t.args, t.source], ['/usr/bin/my-dap', [], 'legacy-setting']);
    });

    it('ignores a legacy setting that only names the default binary', () => {
        const t = resolveTool('run', EXT, config({ 'runner.path': 'hurl-runner' }), () => true);
        assert.strictEqual(t.source, 'bundled');
    });

    it('uses the bundled binary when present', () => {
        const t = resolveTool('run', EXT, config({}), (p) => p === bundledBinaryPath(EXT));
        assert.deepStrictEqual([t.command, t.args], [path.join(EXT, 'bin', `hurl-tools${exe}`), ['run']]);
    });

    it('falls back to hurl-tools on PATH', () => {
        const t = resolveTool('lsp', EXT, config({}), () => false);
        assert.deepStrictEqual([t.command, t.args, t.source], [`hurl-tools${exe}`, ['lsp'], 'path']);
    });
});

describe('terminalPathDir', () => {
    const abs = path.resolve('/opt/tools');
    it('puts the bundled binary\'s folder on the terminal PATH', () => {
        const t = resolveTool('run', EXT, config({}), (p) => p === bundledBinaryPath(EXT));
        assert.strictEqual(terminalPathDir(t), path.join(EXT, 'bin'));
    });

    it('uses the folder of hurl.server.path when it names hurl-tools', () => {
        const command = path.join(abs, `hurl-tools${exe}`);
        assert.strictEqual(terminalPathDir({ command, args: ['run'], source: 'setting' }), abs);
    });

    it('leaves PATH alone for other programs, relative paths and hurl-tools already on PATH', () => {
        assert.strictEqual(terminalPathDir({ command: path.join(abs, 'my-wrapper.sh'), args: ['run'], source: 'setting' }), undefined);
        assert.strictEqual(terminalPathDir({ command: 'hurl-tools', args: ['run'], source: 'setting' }), undefined);
        assert.strictEqual(terminalPathDir({ command: `hurl-tools${exe}`, args: ['run'], source: 'path' }), undefined);
        assert.strictEqual(terminalPathDir({ command: path.join(abs, 'hurl-runner'), args: [], source: 'legacy-setting' }), undefined);
    });
});
