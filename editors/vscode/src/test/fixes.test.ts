import * as assert from 'assert';
import { capturedNames, closest, LineEdit, moveQueryToSection, predicateTypo } from '../fixes';

function apply(lines: string[], edits: LineEdit[]): string {
    const out = [...lines];
    for (const e of [...edits].sort((a, b) => b.line - a.line)) {
        if (e.insert) {
            out.splice(e.line, 0, e.text);
        } else {
            out[e.line] = e.text;
        }
    }
    return out.join('\n');
}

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

    it('moves an inline query string to a new [Query] after the headers', () => {
        const lines = ['GET {{host}}/pets?b={{user}}&limit=10&q=a%20b#top', 'Accept: application/json', '[Options]', 'insecure: true', 'HTTP 200'];
        assert.strictEqual(
            apply(lines, moveQueryToSection(lines, 0)!),
            ['GET {{host}}/pets#top', 'Accept: application/json', '[Query]', 'b: {{user}}', 'limit: 10', 'q: a b', '[Options]', 'insecure: true', 'HTTP 200'].join('\n')
        );
    });

    it('adds to the [Query] the request already has', () => {
        const lines = ['GET {{host}}/pets?b={{user}}', '[Query]', 'limit: 10', '', 'HTTP 200', '[Query]'];
        assert.strictEqual(apply(lines, moveQueryToSection(lines, 0)!), ['GET {{host}}/pets', '[Query]', 'limit: 10', 'b: {{user}}', '', 'HTTP 200', '[Query]'].join('\n'));
        assert.strictEqual(moveQueryToSection(['GET {{host}}/pets'], 0), undefined);
        assert.strictEqual(moveQueryToSection(['# GET x?y=1'], 0), undefined);
    });
});
