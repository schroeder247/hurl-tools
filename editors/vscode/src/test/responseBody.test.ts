import * as assert from 'assert';
import { bodyFileName, bodyKind, formatBytes, hexDump, responseBytes, XML_TREE_SCRIPT } from '../responseBody';
import { responseAssert, responseQuery, suggestedCaptureName, valueAtPath } from '../responseQuery';

describe('bodyKind', () => {
    it('follows the Content-Type', () => {
        assert.strictEqual(bodyKind('application/json; charset=utf-8', '{}'), 'json');
        assert.strictEqual(bodyKind('application/problem+json', '{}'), 'json');
        assert.strictEqual(bodyKind('application/xml', '<a/>'), 'xml');
        assert.strictEqual(bodyKind('text/xml', '<a/>'), 'xml');
        assert.strictEqual(bodyKind('application/soap+xml', '<a/>'), 'xml');
        assert.strictEqual(bodyKind('text/html', '<p>'), 'html');
        assert.strictEqual(bodyKind('text/csv', 'a,b'), 'text');
        assert.strictEqual(bodyKind('image/png', undefined), 'image');
        assert.strictEqual(bodyKind('application/pdf', undefined), 'binary');
    });

    it('sniffs the body when the type says little', () => {
        assert.strictEqual(bodyKind('', '  [1]'), 'json');
        assert.strictEqual(bodyKind('text/plain', '<?xml version="1.0"?><a/>'), 'xml');
        assert.strictEqual(bodyKind('', '<note id="1">x</note>'), 'xml');
        assert.strictEqual(bodyKind('', '<!DOCTYPE html><html></html>'), 'html');
        assert.strictEqual(bodyKind('text/plain', 'hello <b>'), 'text');
    });
});

describe('response body files', () => {
    it('reads text and binary bodies as bytes', () => {
        const call = (response: object) => ({ calls: [{ response: { headers: [], ...response } }] });
        assert.deepStrictEqual(Array.from(responseBytes(call({ bodyBase64: '/wA=' }))!), [255, 0]);
        assert.strictEqual(Buffer.from(responseBytes(call({ bodyText: 'hé' }))!).toString('utf8'), 'hé');
        assert.strictEqual(responseBytes(call({ bodyText: '' })), undefined);
        assert.strictEqual(responseBytes({ calls: [] }), undefined);
    });

    it('names the file from Content-Disposition, else the type', () => {
        assert.strictEqual(bodyFileName([{ name: 'Content-Disposition', value: 'attachment; filename="report.pdf"' }]), 'report.pdf');
        assert.strictEqual(bodyFileName([{ name: 'content-disposition', value: "attachment; filename*=UTF-8''r%C3%A9sum%C3%A9.txt" }]), 'résumé.txt');
        assert.strictEqual(bodyFileName([{ name: 'Content-Disposition', value: 'attachment; filename="../../etc/passwd"' }]), 'passwd');
        assert.strictEqual(bodyFileName([{ name: 'Content-Type', value: 'image/png' }]), 'response.png');
        assert.strictEqual(bodyFileName([{ name: 'Content-Type', value: 'application/vnd.api+json' }]), 'response.json');
        assert.strictEqual(bodyFileName([]), 'response.bin');
    });

    it('dumps bytes as hex with offsets and ASCII', () => {
        const dump = hexDump(Buffer.from('Hello, Hurl!\x00\x01\x02\x03ABCD'));
        assert.strictEqual(dump.split('\n')[0], '00000000  48 65 6c 6c 6f 2c 20 48 75 72 6c 21 00 01 02 03  Hello, Hurl!....');
        assert.strictEqual(dump.split('\n')[1], '00000010  41 42 43 44                                      ABCD');
        assert.strictEqual(hexDump(new Uint8Array(100), 32).split('\n').length, 2);
        assert.strictEqual(formatBytes(2048), '2.0 KB');
    });
});

describe('response viewer queries', () => {
    it('writes JSONPath asserts and captures', () => {
        assert.strictEqual(responseAssert({ jsonPath: '$.name', value: '"Ada"' }), 'jsonpath "$.name" == "Ada"');
        assert.strictEqual(responseQuery({ jsonPath: '$.items[0]', value: '1' }), 'jsonpath "$.items[0]"');
        assert.strictEqual(suggestedCaptureName({ jsonPath: '$.items[0]' }), 'items');
    });

    it('writes XPath asserts for text, attributes and elements', () => {
        assert.strictEqual(
            responseAssert({ xpath: '/_:feed/_:title', expr: 'normalize-space(/_:feed/_:title)', value: '"News"' }),
            'xpath "normalize-space(/_:feed/_:title)" == "News"'
        );
        assert.strictEqual(responseAssert({ xpath: '/order/@id', value: '"42"' }), 'xpath "string(/order/@id)" == "42"');
        assert.strictEqual(responseAssert({ xpath: '/order/items' }), 'xpath "/order/items" exists');
        assert.strictEqual(suggestedCaptureName({ xpath: '/order/@id' }), 'id');
        assert.strictEqual(suggestedCaptureName({ xpath: '/_:feed/_:entry[2]' }), 'entry');
    });
});

describe('XML tree script', () => {
    // It runs in the response viewer's one <script>: a syntax error there stops every
    // button and tab of the viewer, not just the XML tree.
    it('parses', () => {
        assert.doesNotThrow(() => new Function(XML_TREE_SCRIPT));
    });

    it('collapses whitespace in text nodes with a regex, not raw control characters', () => {
        assert.doesNotMatch(XML_TREE_SCRIPT, /[\t\r]|\[ \n/);
    });
});

describe('response tree contexts (large and odd bodies)', () => {
    it('objects and arrays assert on their shape, not their JSON', () => {
        assert.strictEqual(responseAssert({ jsonPath: '$.users', kind: 'array', count: 3 }), 'jsonpath "$.users" count == 3');
        assert.strictEqual(responseAssert({ jsonPath: '$.user', kind: 'object', count: 2 }), 'jsonpath "$.user" exists');
    });
    it('values are found again by the paths the tree writes', () => {
        const body = { a: { 'odd key': [1, { "it's": 'x' }] }, b: null };
        assert.strictEqual(valueAtPath(body, "$.a['odd key'][1]['it\\'s']"), 'x');
        assert.deepStrictEqual(valueAtPath(body, '$.a'), body.a);
        assert.strictEqual(valueAtPath(body, '$'), body);
        assert.strictEqual(valueAtPath(body, '$.b.c'), undefined);
        assert.strictEqual(valueAtPath(body, '$.nope[3]'), undefined);
    });
});
