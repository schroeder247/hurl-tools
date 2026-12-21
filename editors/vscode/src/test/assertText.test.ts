import * as assert from 'assert';
import { assertRows, perLine } from '../assertText';

describe('assertRows', () => {
    const file = 'GET https://example.org\nHTTP 200\n[Asserts]\njsonpath "$.name" == "Ada"\n';

    it('names each assert by its line, and tells the status line checks apart', () => {
        const rows = assertRows([
            { line: 2, success: true }, { line: 2, success: true },
            { line: 4, success: false, message: 'actual: string <Bob>' }
        ], file);
        // `HTTP 200` names no version: its version check is not listed (or counted).
        assert.deepStrictEqual(rows.map((r) => r.text), ['status 200', 'jsonpath "$.name" == "Ada"']);
        assert.strictEqual(rows[1].message, 'actual: string <Bob>');
        assert.strictEqual(rows[0].message, undefined);
        const versioned = assertRows([{ line: 2, success: true }, { line: 2, success: true }], 'GET https://example.org\nHTTP/2 200\n');
        assert.deepStrictEqual(versioned.map((r) => r.text), ['HTTP version (HTTP/2)', 'status 200']);
    });

    it('counts a status line once, keeping every failure', () => {
        const pass = { line: 2, success: true };
        assert.deepStrictEqual(perLine([pass, { ...pass }, { line: 4, success: true }]).map((a) => a.line), [2, 4]);
        const ko = { line: 2, success: false, message: 'actual 404' };
        assert.deepStrictEqual(perLine([pass, ko]), [ko]);
        const tests = [{ line: 1, success: true, test: 'a' }, { line: 1, success: true, test: 'b' }];
        assert.strictEqual(perLine(tests).length, 2);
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
