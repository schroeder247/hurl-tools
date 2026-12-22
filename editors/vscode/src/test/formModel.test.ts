import * as assert from 'assert';
import { applyLineEdit, escapeKey, escapeValue, formEdit, FormOp, parseRequestForm, splitKeyValue, unescapeHurl } from '../formModel';

const FILE = [
    '# Sign up',                                  // 0
    'POST {{host}}/users',                        // 1
    'Accept: application/json # want JSON',       // 2
    'X-Trace: {{trace_id}}',                      // 3
    '[Query]',                                    // 4
    'expand: teams',                              // 5
    '[FormParams]',                               // 6
    'name: Ada Lovelace',                         // 7
    '# a comment stays',                          // 8
    'note: 50\\# off',                            // 9
    'HTTP 201',                                   // 10
    '[Asserts]',                                  // 11
    'jsonpath "$.id" exists',                     // 12
    '',                                           // 13
    'POST {{host}}/avatar',                       // 14
    '[Multipart]',                                // 15
    'user: 42',                                   // 16
    'photo: file,data/my\\ photo.png; image/png', // 17
    '',                                           // 18
    'PUT {{host}}/users/1',                       // 19
    'Content-Type: application/json',             // 20
    '{"name": "Ada"}',                            // 21
    'HTTP 200',                                   // 22
    ''
].join('\n');

const edit = (text: string, line: number, op: FormOp) => {
    const e = formEdit(text, line, op);
    assert.ok(e, `an edit for ${JSON.stringify(op)}`);
    return applyLineEdit(text, e);
};

describe('request form model', () => {
    it('reads headers, query and form rows, unescaping values', () => {
        const f = parseRequestForm(FILE, 1)!;
        assert.strictEqual(f.method, 'POST');
        assert.deepStrictEqual(f.sections.headers!.fields.map((x) => [x.name, x.value]), [['Accept', 'application/json'], ['X-Trace', '{{trace_id}}']]);
        assert.deepStrictEqual(f.sections.query!.fields.map((x) => [x.name, x.value]), [['expand', 'teams']]);
        assert.strictEqual(f.sections.form!.name, 'FormParams');
        assert.deepStrictEqual(f.sections.form!.fields.map((x) => [x.name, x.value, x.line]), [['name', 'Ada Lovelace', 7], ['note', '50# off', 9]]);
        assert.strictEqual(f.sections.multipart, undefined);
        assert.strictEqual(f.requestEnd, 10);
        assert.strictEqual(f.otherBody, undefined);
    });

    it('reads multipart files with their content type, from any line of the entry', () => {
        const f = parseRequestForm(FILE, 17)!;
        assert.strictEqual(f.line, 14);
        assert.deepStrictEqual(f.sections.multipart!.fields.map((x) => [x.name, x.value, !!x.file, x.contentType]), [
            ['user', '42', false, undefined],
            ['photo', 'data/my photo.png', true, 'image/png']
        ]);
    });

    it('marks a body it does not edit', () => {
        const f = parseRequestForm(FILE, 19)!;
        assert.strictEqual(f.otherBody, 'JSON');
        assert.deepStrictEqual(f.sections.headers!.fields.map((x) => x.name), ['Content-Type']);
    });

    it('edits one row and keeps its comment', () => {
        const out = edit(FILE, 1, { op: 'set', kind: 'headers', index: 0, name: 'Accept', value: 'text/html' });
        assert.strictEqual(out.split('\n')[2], 'Accept: text/html # want JSON');
        const out2 = edit(FILE, 1, { op: 'set', kind: 'form', index: 1, name: 'note', value: 'a#b\\c' });
        assert.strictEqual(out2.split('\n')[9], 'note: a\\#b\\\\c');
        assert.strictEqual(parseRequestForm(out2, 1)!.sections.form!.fields[1].value, 'a#b\\c', 'round-trips');
    });

    it('adds rows at the end of a section, or creates the section in place', () => {
        const a = edit(FILE, 1, { op: 'add', kind: 'form', name: 'email', value: 'ada@example.com' });
        assert.strictEqual(a.split('\n')[10], 'email: ada@example.com');
        const b = edit(FILE, 19, { op: 'add', kind: 'query', name: 'dry', value: 'true' });
        assert.deepStrictEqual(b.split('\n').slice(20, 24), ['Content-Type: application/json', '[Query]', 'dry: true', '{"name": "Ada"}']);
        const c = edit(FILE, 14, { op: 'add', kind: 'headers', name: 'Authorization', value: 'Bearer {{token}}' });
        assert.strictEqual(c.split('\n')[15], 'Authorization: Bearer {{token}}');
        const d = edit(FILE, 14, { op: 'add', kind: 'multipart', name: 'cv', value: 'cv.pdf', file: true, contentType: '' });
        assert.strictEqual(d.split('\n')[18], 'cv: file,cv.pdf;');
    });

    it('puts a new section after a section whose rows have comments between them', () => {
        const text = ['POST http://x/p', '[FormParams]', '# note', 'city: London', '', 'HTTP 200'].join('\n');
        const out = edit(text, 0, { op: 'add', kind: 'query', name: 'q', value: '1' });
        assert.deepStrictEqual(out.split('\n').slice(1, 6), ['[FormParams]', '# note', 'city: London', '[Query]', 'q: 1']);
    });

    it('removes rows, and the section header with its last row', () => {
        const a = edit(FILE, 1, { op: 'remove', kind: 'query', index: 0 });
        assert.ok(!a.includes('[Query]') && !a.includes('expand'));
        assert.strictEqual(a.split('\n')[4], '[FormParams]');
        const b = edit(FILE, 1, { op: 'remove', kind: 'form', index: 0 });
        assert.ok(b.includes('[FormParams]') && !b.includes('Ada Lovelace'));
    });

    it('converts form to multipart and back, keeping the long or short name', () => {
        const a = edit(FILE, 1, { op: 'convert', from: 'form', to: 'multipart' });
        assert.strictEqual(a.split('\n')[6], '[MultipartFormData]');
        const b = edit(FILE, 14, { op: 'add', kind: 'multipart', name: 'x', value: '1' });
        assert.strictEqual(formEdit(b, 14, { op: 'convert', from: 'multipart', to: 'form' }), undefined, 'file rows cannot go to [Form]');
    });

    it('splits and escapes like Hurl', () => {
        assert.deepStrictEqual(splitKeyValue('a\\:b: c\\#d # note'), { key: 'a\\:b', value: 'c\\#d', comment: '# note' });
        assert.strictEqual(unescapeHurl('x\\u{41}\\n'), 'xA\n');
        assert.strictEqual(escapeValue('line1\nline2'), 'line1\\nline2');
    });
});

describe('names and values Hurl takes only escaped', () => {
    const names = ['a b', 'x"y', 'a,b', 'a=b', "it's", '100%', '😀', '[0]', 'a[]', '`t`', 'a:b', 'a#b', 'a\\b', 'été', '{j', '$x', '{{ v }}'];

    it('reads every name back as it was typed', () => {
        for (const kind of ['headers', 'query', 'multipart'] as const) {
            let text = 'GET http://a\nHTTP 200\n';
            for (const name of names) {
                text = applyLineEdit(text, formEdit(text, 0, { op: 'add', kind, name, value: 'v #1 \\ {{x}}' })!);
            }
            const fields = parseRequestForm(text, 0)!.sections[kind]!.fields;
            assert.deepStrictEqual(fields.map((f) => f.name), names, kind);
            assert.ok(fields.every((f) => f.value === 'v #1 \\ {{x}}'));
        }
        assert.strictEqual(escapeKey('a b'), 'a\\u{20}b');
        assert.strictEqual(escapeKey('[0]'), '\\u{5b}0]');
        assert.strictEqual(escapeKey('{{a}} b'), '{{a}}\\u{20}b');
    });

    it('leaves out rows without a name', () => {
        const text = 'GET http://a\nX: 1\n';
        assert.strictEqual(formEdit(text, 0, { op: 'add', kind: 'headers', name: ' ', value: 'v' }), undefined);
        assert.strictEqual(formEdit(text, 0, { op: 'set', kind: 'headers', index: 0, name: '', value: 'v' }), undefined);
    });

    it('escapes # in file names and control characters in values', () => {
        const e = formEdit('POST http://a\n', 0, { op: 'add', kind: 'multipart', name: 'f', value: 'a #1.txt', file: true })!;
        assert.strictEqual(e.lines[1], 'f: file,a\\ \\#1.txt;');
        assert.strictEqual(escapeValue('a\u0001b'), 'a\\u{1}b');
        assert.strictEqual(unescapeHurl('\\u{FFFFFFF}'), '\\u{FFFFFFF}');
    });
});
