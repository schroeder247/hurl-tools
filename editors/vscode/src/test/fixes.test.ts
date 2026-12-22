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

describe('moving a query with escapes', () => {
    it('keeps what is sent', () => {
        const lines = ['GET http://a/x?a=%23h&b=1+2&c%20d=x%5Cy&g=%20lead&h={{v}}%3A&i=%7B%7Bn', '[Query] # more', 'z: 1', 'HTTP 200'];
        const edits = moveQueryToSection(lines, 0)!;
        assert.strictEqual(edits[0].text, 'GET http://a/x');
        assert.strictEqual(edits[1].line, 3);
        assert.strictEqual(edits[1].text, ['a: \\#h', 'b: 1 2', 'c\\u{25}20d: x\\\\y', 'g: \\u{20}lead', 'h: {{v}}:', 'i: \\u{7b}{n'].join('\n'));
    });

    it('reads captures of a section with a comment', () => {
        assert.deepStrictEqual(capturedNames('GET http://a\nHTTP 200\n[Captures] # ids\nid: status\n'), ['id']);
    });
});
