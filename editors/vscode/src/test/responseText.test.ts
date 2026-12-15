import * as assert from 'assert';
import { prettyXml, queryRows, responseBody, responseForDiff, runForDiff } from '../responseText';

const res = (headers: [string, string][], body: { bodyText?: string; bodyBase64?: string }, status = 200) => ({
    calls: [{ request: { method: 'GET', url: 'http://x/a' }, response: { status, headers: headers.map(([name, value]) => ({ name, value })), ...body } }]
});

describe('response documents', () => {
    it('pretty-prints JSON and names it .json', () => {
        const r = responseBody(res([['Content-Type', 'application/json']], { bodyText: '{"a":[1,2]}' }));
        assert.strictEqual(r.ext, 'json');
        assert.strictEqual(r.text, '{\n  "a": [\n    1,\n    2\n  ]\n}');
    });

    it('sniffs JSON served as text/plain', () => {
        assert.strictEqual(responseBody(res([['Content-Type', 'text/plain']], { bodyText: '[1]' })).ext, 'json');
    });

    it('indents XML, keeping text elements on one line', () => {
        const r = responseBody(res([['Content-Type', 'application/xml']], { bodyText: '<?xml version="1.0"?><a><b>1</b><c x="y"/><!-- n --></a>' }));
        assert.strictEqual(r.ext, 'xml');
        assert.strictEqual(r.text, '<?xml version="1.0"?>\n<a>\n  <b>1</b>\n  <c x="y"/>\n  <!-- n -->\n</a>');
    });

    it('leaves XML it cannot balance as it was', () => {
        assert.strictEqual(prettyXml('<a><b></a>'), '<a><b></a>');
    });

    it('shows a note for binary and for bodies the cache did not keep', () => {
        assert.match(responseBody(res([['Content-Type', 'image/png']], { bodyBase64: 'AAEC' })).text, /binary body, 3 bytes, image\/png/);
        const missing = responseBody(res([['Content-Length', '4096']], {}));
        assert.strictEqual(missing.ext, 'txt');
        assert.match(missing.text, /body not kept: 4\.0 KB/);
        assert.strictEqual(responseBody({ calls: [] }).text, '(no response)');
    });

    it('puts status and headers in comments of the body language for diffs', () => {
        const json = responseForDiff(res([['Content-Type', 'application/json']], { bodyText: '{}' }, 201));
        assert.strictEqual(json.ext, 'jsonc');
        assert.strictEqual(json.text, '// HTTP 201\n// Content-Type: application/json\n\n{}');
        const xml = responseForDiff(res([['Content-Type', 'text/xml']], { bodyText: '<a/>' }));
        assert.strictEqual(xml.text, '<!--\n  HTTP 200\n  Content-Type: text/xml\n-->\n<a/>');
        const text = responseForDiff(res([], { bodyText: 'hi' }));
        assert.strictEqual(text.text, 'HTTP 200\n\nhi');
    });

    it('lays out a whole run with one heading per request', () => {
        const r = runForDiff([{ line: 3, ...res([], { bodyText: 'x' }) }, { line: 9, calls: [], request: 'POST http://x/b' }]);
        assert.strictEqual(r.text, '### line 3: GET http://x/a\nHTTP 200\n\nx\n\n### line 9: POST http://x/b\n(no response)');
    });

    it('lists the query parameters a request was sent with', () => {
        assert.deepStrictEqual(queryRows({ url: 'https://h.io/pets?b=o%27brien%20x&limit=10#top' }), [['b', "o'brien x"], ['limit', '10']]);
        assert.deepStrictEqual(queryRows({ url: 'https://h.io/pets?x=1', query_string: [{ name: 'limit', value: '10' }] }), [['limit', '10']]);
        assert.deepStrictEqual(queryRows({ url: 'https://h.io/pets' }), []);
    });
});
