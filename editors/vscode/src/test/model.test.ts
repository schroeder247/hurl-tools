import * as assert from 'assert';
import * as fs from 'fs';
import * as path from 'path';
import {
    buildPipeline, entryAtLine, entryLabel, hurlLiteral, jsonPathOf, parseEntries,
    commentLines, joinCells, pipelineToMermaid, sectionInsertion, splitCells
} from '../model';
import { parseJson } from '../json';

const FILE = [
    '# Log in',                                   // 0
    'POST {{host}}/login',                        // 1
    'Content-Type: application/json',             // 2
    '```json',                                    // 3
    '{"user": "{{user}}", "GET": "x"}',           // 4
    'GET inside a body is not a request',         // 5
    '```',                                        // 6
    'HTTP 200',                                   // 7
    '[Captures]',                                 // 8
    'token: jsonpath "$.token"',                  // 9
    '',                                           // 10
    'GET {{host}}/users/me',                      // 11
    'Authorization: Bearer {{token}}',            // 12
    'HTTP 200',                                   // 13
    '[Asserts]',                                  // 14
    'jsonpath "$.id" exists',                     // 15
    '',                                           // 16
    'DELETE https://example.org/sessions/{{token}}', // 17
    ''
].join('\n');

describe('parseEntries', () => {
    it('finds the requests that the Rust crates and the Neovim plugin find', () => {
        const dir = path.join(__dirname, '../../src/test/fixtures/requests');
        const found = parseEntries(fs.readFileSync(path.join(dir, 'requests.hurl'), 'utf8'));
        assert.deepStrictEqual(
            found.map((e) => [e.line + 1, e.method]),
            JSON.parse(fs.readFileSync(path.join(dir, 'requests.json'), 'utf8'))
        );
    });

    const entries = parseEntries(FILE);

    it('finds request lines and skips multiline bodies', () => {
        assert.deepStrictEqual(entries.map((e) => [e.index, e.line, e.method]), [
            [1, 1, 'POST'], [2, 11, 'GET'], [3, 17, 'DELETE']
        ]);
    });

    it('records end lines without trailing blanks', () => {
        assert.deepStrictEqual(entries.map((e) => e.endLine), [9, 15, 17]);
    });

    it('collects captures, uses, status and asserts lines', () => {
        assert.deepStrictEqual(entries[0].captures, ['token']);
        assert.deepStrictEqual(entries[0].uses, ['host', 'user']);
        assert.deepStrictEqual(entries[1].uses, ['host', 'token']);
        assert.strictEqual(entries[1].statusLine, 13);
        assert.strictEqual(entries[1].assertsLine, 14);
        assert.strictEqual(entries[2].statusLine, undefined);
    });

    it('maps a line to its entry', () => {
        assert.strictEqual(entryAtLine(entries, 0), undefined);
        assert.strictEqual(entryAtLine(entries, 12)?.index, 2);
        assert.strictEqual(entryAtLine(entries, 40)?.index, 3);
    });

    it('gives the comment block above a request (# @name, hooks) to that request', () => {
        const text = '# Users API\n# @name list\nGET {{host}}/users\nHTTP 200\n\n# @name one\n# @before sign.js\nGET {{host}}/users/1\nHTTP 200\n';
        const es = parseEntries(text);
        assert.deepStrictEqual([0, 1, 2, 3, 4].map((l) => entryAtLine(es, l, text)?.index), [1, 1, 1, 1, 1]);
        assert.deepStrictEqual([5, 6, 7].map((l) => entryAtLine(es, l, text)?.index), [2, 2, 2]);
        assert.strictEqual(entryAtLine(es, 0), undefined, 'without the text, as before');
    });

    it('reads # @name from the comment lines right above the request', () => {
        const text = '# @name list\n# Lists users\nGET {{host}}/users\nHTTP 200\n\n# @name stale\n\nGET {{host}}/a\n\nGET {{host}}/b\n# @name next\n';
        assert.deepStrictEqual(parseEntries(text).map((e) => e.name), ['list', undefined, undefined]);
        assert.strictEqual(entries[0].name, undefined);
    });

    it('labels entries without the host', () => {
        assert.strictEqual(entryLabel(entries[1]), 'GET /users/me');
        assert.strictEqual(entryLabel(entries[2]), 'DELETE /sessions/{{token}}');
    });
});

describe('buildPipeline', () => {
    const p = buildPipeline(parseEntries(FILE));

    it('links captures to later uses', () => {
        assert.deepStrictEqual(p.edges, [
            { from: 1, to: 2, variable: 'token' },
            { from: 1, to: 3, variable: 'token' }
        ]);
    });

    it('lists external inputs', () => {
        assert.deepStrictEqual(p.inputs, [{ name: 'host', usedBy: [1, 2] }, { name: 'user', usedBy: [1] }]);
    });

    it('exports Mermaid', () => {
        const m = pipelineToMermaid(p);
        assert.ok(m.startsWith('flowchart TD\n'));
        assert.ok(m.includes('e1 -- token --> e2'));
        assert.ok(m.includes('in_host --> e1'));
    });
});

describe('jsonPathOf and hurlLiteral', () => {
    it('builds JSONPath with bracket notation where needed', () => {
        assert.strictEqual(jsonPathOf(['users', 0, 'first-name']), "$.users[0]['first-name']");
        assert.strictEqual(jsonPathOf([]), '$');
    });

    it('formats predicate values', () => {
        assert.strictEqual(hurlLiteral('a"b'), '"a\\"b"');
        assert.strictEqual(hurlLiteral(3), '3');
        assert.strictEqual(hurlLiteral(null), 'null');
        assert.strictEqual(hurlLiteral(true), 'true');
    });
});

describe('sectionInsertion', () => {
    const entries = parseEntries(FILE);

    it('appends to an existing [Asserts] section', () => {
        const e = sectionInsertion(FILE, entries[1], 'Asserts', 'status == 200', 200);
        assert.deepStrictEqual(e, { atLine: 16, text: 'status == 200\n' });
    });

    it('adds a section after the status line', () => {
        const e = sectionInsertion(FILE, entries[0], 'Asserts', 'jsonpath "$.ok" == true', 200);
        assert.deepStrictEqual(e, { atLine: 10, text: '[Asserts]\njsonpath "$.ok" == true\n' });
    });

    it('adds the status line when the entry has none', () => {
        const e = sectionInsertion(FILE, entries[2], 'Captures', 'x: header "X"', 204);
        assert.deepStrictEqual(e, { atLine: 18, text: 'HTTP 204\n[Captures]\nx: header "X"\n' });
    });

    it('inserts before the comments that name and hook the next request', () => {
        const next = '\n# @name second\n# @before sign.js\nGET http://b\nHTTP 200\n';
        for (const [first, atLine, text] of [
            ['GET http://a\nHTTP 200\n[Captures]\nid: jsonpath "$.id"\n', 4, '[Asserts]\nstatus == 200\n'],
            ['GET http://a\nHTTP 200\n[Asserts]\n# why\nbody exists\n', 5, 'status == 200\n'],
            ['GET http://a\nHTTP 200\n', 2, '[Asserts]\nstatus == 200\n'],
            ['GET http://a\n', 1, 'HTTP 200\n[Asserts]\nstatus == 200\n']
        ] as const) {
            const file = first + next;
            assert.deepStrictEqual(sectionInsertion(file, parseEntries(file)[0], 'Asserts', 'status == 200', 200), { atLine, text }, first);
        }
    });
});

describe('splitCells and joinCells', () => {
    it('keeps CRLF files byte for byte, with LF cells whose lines match the file', () => {
        const text = 'GET http://a\r\nHTTP 200\r\n\r\n# second\r\nGET http://b\r\nHTTP 200\r\n';
        const { cells, trailingNewline, eol } = splitCells(text);
        assert.ok(cells.every((c) => !c.includes('\r')));
        assert.deepStrictEqual(cells.map((c) => c.split('\n').length), [3, 3]);
        assert.strictEqual(joinCells(cells, trailingNewline, eol), text);
    });

    it('round-trips a file byte for byte', () => {
        for (const text of [FILE, FILE.trimEnd(), '', '# only a comment\n', 'GET https://a\n\n\n# next\nGET https://b']) {
            const { cells, trailingNewline } = splitCells(text);
            assert.strictEqual(joinCells(cells, trailingNewline), text);
        }
    });

    it('keeps the comment above an entry in its cell', () => {
        const { cells } = splitCells(FILE);
        assert.strictEqual(cells.length, 3);
        assert.ok(cells[0].startsWith('# Log in\nPOST'));
        assert.ok(cells[1].startsWith('GET {{host}}/users/me'));
    });
});

describe('odd but valid Hurl', () => {
    it('reads comments after the request, response and section lines', () => {
        const [e] = parseEntries('GET {{host}}/a # first\nHTTP 200 # fine\n[Captures] # keep\nid: jsonpath "$.id"\n[Asserts] # check\nstatus == 200\n');
        assert.deepStrictEqual([e.url, e.statusLine, e.assertsLine, e.captures], ['{{host}}/a', 1, 4, ['id']]);
    });

    it('reads a multiline string that starts inside an assert', () => {
        const entries = parseEntries('GET http://a/1\nHTTP 200\n[Asserts]\nbody == ```\nGET http://no/request\n# no comment\n```\n\nGET http://a/2\n');
        assert.deepStrictEqual(entries.map((e) => e.url), ['http://a/1', 'http://a/2']);
    });

    it('adds sections before the body the response is compared with', () => {
        const add = (text: string) => {
            const at = sectionInsertion(text, parseEntries(text)[0], 'Asserts', 'status == 200', 200);
            const lines = text.split('\n');
            lines.splice(at.atLine, 0, ...at.text.trimEnd().split('\n'));
            return lines.join('\n');
        };
        for (const body of ['{\n  "a": 1\n}', '[1, 2]', '<a/>', '```json\n[Asserts]\n```', '`one line`', 'file,a.json;', 'true']) {
            assert.strictEqual(add(`GET http://a\nHTTP 200\n${body}\n`), `GET http://a\nHTTP 200\n[Asserts]\nstatus == 200\n${body}\n`);
            assert.strictEqual(add(`GET http://a\nHTTP 200\nx: y\n[Asserts] # c\nbytes count > 1\n${body}\n`),
                `GET http://a\nHTTP 200\nx: y\n[Asserts] # c\nbytes count > 1\nstatus == 200\n${body}\n`);
        }
        assert.strictEqual(add('GET http://a\nHTTP 200\n{{name}}: x\n'), 'GET http://a\nHTTP 200\n{{name}}: x\n[Asserts]\nstatus == 200\n');
    });

    it('writes values that Hurl reads back as they are', () => {
        assert.strictEqual(hurlLiteral('a {{b}} {{{'), '"a \\u{7b}{b}} \\u{7b}\\u{7b}{"');
        assert.strictEqual(hurlLiteral('\u0001\\u0001 \ud83d \n'), '"\\u{1}\\\\u0001 \\u{fffd} \\n"');
        assert.deepStrictEqual([1e21, 1e-7, -1.5e-3, 1.25e2, 0].map(hurlLiteral), ['1000000000000000000000', '0.0000001', '-0.0015', '125', '0']);
        assert.strictEqual(hurlLiteral(parseJson('12345678901234567890')), '12345678901234567890');
        // No way to write these in Hurl.
        assert.strictEqual(hurlLiteral(parseJson('1e400')), undefined);
        assert.strictEqual(hurlLiteral(parseJson('-98765432109876543210')), undefined);
    });

    it('writes Markdown as comments, line for line', () => {
        assert.strictEqual(commentLines('# Title\n\nGET ready'), '# # Title\n#\n# GET ready');
    });
});
