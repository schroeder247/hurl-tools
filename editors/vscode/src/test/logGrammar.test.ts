import * as assert from 'assert';
import * as fs from 'fs';
import * as path from 'path';
import * as onig from 'vscode-oniguruma';
import * as tm from 'vscode-textmate';
import { formatRun, gist } from '../logFormat';

/**
 * The "Hurl" output channel's grammar: methods and statuses colored by kind (like the
 * response viewer's bar), pass and fail marks, durations, Hurl's errors, hook output and
 * JSON bodies.
 */

const root = path.resolve(__dirname, '../../');
let grammar: tm.IGrammar;

before(async () => {
    const wasm = fs.readFileSync(require.resolve('vscode-oniguruma/release/onig.wasm'));
    await onig.loadWASM(wasm.buffer.slice(wasm.byteOffset, wasm.byteOffset + wasm.byteLength) as ArrayBuffer).catch(() => undefined);
    const registry = new tm.Registry({
        onigLib: Promise.resolve({
            createOnigScanner: (s: string[]) => new onig.OnigScanner(s),
            createOnigString: (s: string) => new onig.OnigString(s),
        }),
        loadGrammar: async () => tm.parseRawGrammar(fs.readFileSync(path.join(root, 'syntaxes/hurl-log.tmLanguage.json'), 'utf8'), 'hurl-log.tmLanguage.json'),
    });
    grammar = (await registry.loadGrammar('source.hurl-log'))!;
});

function scope(line: string, word: string): string {
    const toks = grammar.tokenizeLine(line, tm.INITIAL).tokens.map((t) => [line.slice(t.startIndex, t.endIndex), t.scopes[t.scopes.length - 1]]);
    const tok = toks.find(([t]) => t === word);
    assert.ok(tok, `no token ${JSON.stringify(word)} in ${JSON.stringify(toks)}`);
    return tok![1];
}

describe('Hurl log grammar', () => {
    it('colors each method and status class differently', () => {
        const seen = new Set<string>();
        for (const m of ['GET', 'POST', 'PUT', 'PATCH', 'DELETE']) {
            const s = scope(`> ${m} https://x/y    (line 3)`, m);
            assert.match(s, new RegExp(`method\\.${m.toLowerCase()}`));
            seen.add(s.split('.')[0] + s.split('.')[1]);
        }
        assert.strictEqual(seen.size, 5, 'five different colors');
        assert.match(scope('< HTTP/1.1 200', '200'), /status\.2xx/);
        assert.match(scope('< HTTP/1.1 302', '302'), /status\.3xx/);
        assert.match(scope('< HTTP/1.1 404', '404'), /status\.4xx/);
        assert.match(scope('< HTTP/1.1 503', '503'), /status\.5xx/);
    });

    it('marks passes, failures, durations, errors, links and hook output', () => {
        assert.match(scope('  ✓ assert, line 4', '✓'), /markup\.inserted/);
        assert.match(scope('  ✗ assert, line 4: actual 500', '✗'), /invalid\.illegal/);
        assert.match(scope('  12 ms', '12 ms'), /constant\.numeric\.duration/);
        assert.match(scope('error: Assert status code', 'error'), /invalid\.illegal\.error/);
        assert.match(scope('  --> /p/a.hurl:13:6', '/p/a.hurl:13:6'), /markup\.underline\.link/);
        assert.match(scope('   |      ^^^ actual value is <500>', '^^^ actual value is <500>'), /invalid\.illegal\.marker/);
        assert.match(scope('[sign.js info] signed', 'sign.js'), /entity\.name\.tag\.script/);
        assert.match(scope('[sign.js error] boom', 'error'), /invalid\.illegal\.level/);
        assert.match(scope('[sign.js warn] hmm', 'warn'), /markup\.changed/);
        assert.match(scope("note: /p/a.hurl:2 failed, so the request after it didn't run", '/p/a.hurl:2'), /markup\.underline\.link/);
    });

    it('colors JSON bodies', () => {
        assert.match(scope('  "name": "Ada",', '"name"'), /property-name/);
        assert.match(scope('  "name": "Ada",', '"Ada"'), /string\.quoted/);
        assert.match(scope('  "age": 42,', '42'), /constant\.numeric/);
        assert.match(scope('  "ok": true', 'true'), /constant\.language/);
    });

    it('covers every line the log writes', () => {
        const text = formatRun(
            {
                file: '/p/a.hurl',
                exitCode: 4,
                stderr: 'error: Assert status code\n  --> /p/a.hurl:6:6\n   |\n 6 | HTTP 200\n   |      ^^^ actual value is <500>',
                finishedAt: new Date(0),
                files: [
                    {
                        entries: [
                            {
                                line: 1,
                                time: 7,
                                captures: [{ name: 'id', value: 42 }],
                                asserts: [{ line: 6, success: false, message: 'actual 500' }],
                                calls: [
                                    {
                                        request: { method: 'POST', url: 'https://x/users', headers: [{ name: 'Accept', value: '*/*' }] },
                                        response: { http_version: 'HTTP/1.1', status: 500, headers: [{ name: 'Content-Type', value: 'application/json' }], bodyText: '{"error":"boom"}' },
                                    },
                                ],
                            },
                        ],
                    },
                ],
            },
            'a.hurl'
        );
        const plain: string[] = [];
        for (const line of text.split('\n')) {
            if (line.trim() === '') {
                continue;
            }
            const toks = grammar.tokenizeLine(line, tm.INITIAL).tokens;
            if (toks.every((t) => t.scopes.length === 1)) {
                plain.push(line);
            }
        }
        assert.deepStrictEqual(plain, ['{', '}'], 'only JSON braces stay uncolored');
    });
});

describe('log assert messages', () => {
    it('are one line: Hurl’s block is in the log once', () => {
        assert.strictEqual(
            gist('error: Assert failure\n  --> a.hurl:5:0\n   |\n 5 | jsonpath "$.name" == "Bo"\n   |   actual:   string <Leanne>\n   |   expected: string <Bo>\n   |'),
            'Assert failure: actual string <Leanne>, expected string <Bo>'
        );
        assert.strictEqual(gist('error: Assert status code\n  --> a.hurl:6:6\n   |\n 6 | HTTP 200\n   |      ^^^ actual value is <500>\n'), 'Assert status code: actual value is <500>');
        assert.strictEqual(gist('plain'), 'plain');
        assert.strictEqual(gist(undefined), 'failed');
    });
});
