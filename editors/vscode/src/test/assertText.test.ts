import * as assert from 'assert';
import { assertRows } from '../assertText';

describe('assertRows', () => {
    const file = 'GET https://example.org\nHTTP 200\n[Asserts]\njsonpath "$.name" == "Ada"\n';

    it('names each assert by its line, and tells the status line checks apart', () => {
        const rows = assertRows([
            { line: 2, success: true }, { line: 2, success: true },
            { line: 4, success: false, message: 'actual: string <Bob>' }
        ], file);
        assert.deepStrictEqual(rows.map((r) => r.text), ['HTTP version (any)', 'status 200', 'jsonpath "$.name" == "Ada"']);
        assert.strictEqual(rows[2].message, 'actual: string <Bob>');
        assert.strictEqual(rows[0].message, undefined);
    });

    it('falls back to the line number when the source is unavailable', () => {
        assert.strictEqual(assertRows([{ line: 9, success: true }], '')[0].text, 'line 9');
    });

    it('names a script hook test by its name and hook', () => {
        const hooked = '# @after check.js\nGET https://example.org\nHTTP 200\n';
        const rows = assertRows([
            { line: 1, success: true, message: "check.js: test 'ok' passed", test: 'ok' },
            { line: 1, success: false, message: "check.js: test 'bad' failed: no", test: 'bad' }
        ], hooked);
        assert.deepStrictEqual(rows.map((r) => r.text), ['test "ok" (check.js)', 'test "bad" (check.js)']);
        assert.strictEqual(rows[0].message, undefined);
        assert.match(rows[1].message ?? '', /failed: no/);
    });
});
