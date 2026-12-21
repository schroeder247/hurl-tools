import * as assert from 'assert';
import { ConfigFinding, parseFindings, replacement, shown } from '../configFindings';

const f = (kind: 'schema' | 'check'): ConfigFinding => ({
    file: '.hurl/settings.json', line: 1, column: 2, endLine: 1, endColumn: 8, severity: 'error', kind, code: 'schema', message: 'x'
});

describe('config findings', () => {
    it('parses the check output, and nothing from garbage', () => {
        assert.strictEqual(parseFindings(JSON.stringify({ version: 1, findings: [f('check')] })).length, 1);
        assert.deepStrictEqual(parseFindings('error: no'), []);
    });
    it('leaves schema findings in open JSON files to VS Code', () => {
        assert.ok(!shown(f('schema'), true));
        assert.ok(shown(f('schema'), false));
        assert.ok(shown(f('check'), true));
        assert.ok(shown({ ...f('schema'), suggestion: 'http' }, true), 'a did-you-mean keeps its quick fix');
        assert.ok(!shown({ ...f('check'), file: 'a.hurl', code: 'hurl-syntax' }, false), 'the language server shows parse errors');
    });
    it('keeps the quotes of a key when renaming it', () => {
        assert.strictEqual(replacement('"htpp"', 'http'), '"http"');
        assert.strictEqual(replacement('htpp', 'http'), 'http');
    });
});
