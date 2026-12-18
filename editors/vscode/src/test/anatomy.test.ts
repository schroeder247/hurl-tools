import * as assert from 'assert';
import { anatomy, bodyKind, indentFolds } from '../anatomy';

const brief = (text: string) => anatomy(text).map((e) => ({ top: e.top, areas: e.areas.map((a) => `${a.start}-${a.end} ${a.label}`) }));

describe('Request anatomy', () => {
    it('splits a request into headers, sections, body and response', () => {
        const text = [
            '# @name login', // 0
            'POST https://x/login', // 1
            'Content-Type: application/json', // 2
            'X-Id: {{id}}', // 3
            '[Query]', // 4
            'lang: en', // 5
            '{', // 6
            '  "a": [1, 2]', // 7
            '}', // 8
            'HTTP 200', // 9
            'Content-Type: application/json', // 10
            '[Captures]', // 11
            'token: jsonpath "$.t"', // 12
            '[Asserts]', // 13
            'status == 200', // 14
            '', // 15
            'GET https://x/me', // 16
            'HTTP 200', // 17
        ].join('\n');
        assert.deepStrictEqual(brief(text), [
            { top: 0, areas: ['2-3 Headers', '4-5 Query parameters', '6-8 Body · JSON', '9-10 Response', '11-12 Captures', '13-14 Asserts'] },
            { top: 16, areas: ['17-17 Response'] },
        ]);
    });

    it('knows every kind of body', () => {
        assert.strictEqual(bodyKind('{'), 'JSON');
        assert.strictEqual(bodyKind('[1, 2]'), 'JSON');
        assert.strictEqual(bodyKind('[Asserts]'), undefined);
        assert.strictEqual(bodyKind('{{token}}: x'), undefined);
        assert.strictEqual(bodyKind('<?xml version="1.0"?>'), 'XML');
        assert.strictEqual(bodyKind('```graphql'), 'GraphQL');
        assert.strictEqual(bodyKind('```'), 'Text');
        assert.strictEqual(bodyKind('```hex'), 'Hex');
        assert.strictEqual(bodyKind('`hello`'), 'Text');
        assert.strictEqual(bodyKind('base64,SGk=;'), 'Base64');
        assert.strictEqual(bodyKind('file,data/a.bin;'), 'File · data/a.bin');
        assert.strictEqual(bodyKind('Accept: */*'), undefined);
    });

    it('keeps fenced bodies whole, even when they look like Hurl', () => {
        const text = ['POST https://x', '```', 'HTTP 200', '[Asserts]', 'X: y', '```', 'HTTP 201'].join('\n');
        assert.deepStrictEqual(brief(text)[0].areas, ['1-5 Body · Text', '6-6 Response']);
    });

    it('folds JSON and XML inside a body by indentation', () => {
        const lines = ['{', '  "a": {', '    "b": 1', '  },', '  "c": [', '    1', '  ]', '}', '<a>', '  <b/>', '</a>'];
        assert.deepStrictEqual(indentFolds(lines, 0, 7), [[0, 7], [1, 3], [4, 6]]);
        assert.deepStrictEqual(indentFolds(lines, 8, 10), [[8, 10]]);
    });

    it('survives hostile input', () => {
        const pieces = ['GET http://x', 'HTTP 200', '```', '{', '}', '[Asserts]', '[Query]', 'a: b', '# c', '', '<a>', '`', 'file,;', 'é: ü'];
        let seed = 7;
        for (let n = 0; n < 2000; n++) {
            const lines: string[] = [];
            for (let i = 0; i < seed % 25; i++) {
                seed = (seed * 1103515245 + 12345) % 2147483648;
                lines.push(pieces[seed % pieces.length]);
            }
            for (const e of anatomy(lines.join('\n'))) {
                for (const a of e.areas) {
                    assert.ok(a.start <= a.end && a.start > e.requestLine && a.end <= e.end, JSON.stringify({ lines, e }));
                }
            }
        }
    });
});
