import * as assert from 'assert';
import { capturedNames, closest, predicateTypo } from '../fixes';

describe('quick fix helpers', () => {
    it('suggests the variable a typo most likely meant', () => {
        assert.deepStrictEqual(closest('hots', ['host', 'user', 'token']), ['host']);
        assert.deepStrictEqual(closest('x', ['host']), []);
    });

    it('finds a misspelled predicate after the query', () => {
        assert.deepStrictEqual(predicateTypo('jsonpath "$.args" exist'), { start: 18, word: 'exist', fix: 'exists' });
        assert.deepStrictEqual(predicateTypo('header "Content-Type" contain "json"')?.fix, 'contains');
        assert.strictEqual(predicateTypo('jsonpath "$.args" exists'), undefined);
        assert.strictEqual(predicateTypo('status == 200'), undefined);
    });

    it('lists captured names', () => {
        assert.deepStrictEqual(capturedNames('GET x\nHTTP 200\n[Captures]\nid: jsonpath "$.id"\n[Asserts]\nfoo: bar\n'), ['id']);
    });
});
