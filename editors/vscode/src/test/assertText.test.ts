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
});
