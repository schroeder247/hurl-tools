import * as assert from 'assert';
import { explainError, formatRun, LogEntry, LogRun, MAX_BODY, parseProblems, runProblems, summarize } from '../logFormat';

const run = (over: Partial<LogRun> = {}): LogRun => ({
    file: '/p/api.hurl',
    exitCode: 0,
    finishedAt: new Date(2026, 11, 14, 12, 0, 0),
    stderr: '',
    files: [{
        entries: [{
            line: 1,
            time: 12,
            captures: [{ name: 'id', value: 42 }],
            asserts: [{ line: 3, success: true }, { line: 3, success: true }, { line: 4, success: false, message: 'actual: 1' }],
            calls: [{
                request: { method: 'GET', url: 'http://x/users', headers: [{ name: 'Accept', value: '*/*' }] },
                response: { http_version: 'HTTP/1.1', status: 200, headers: [{ name: 'Content-Type', value: 'application/json' }], bodyText: '{"a":1}' }
            }]
        }]
    }],
    ...over
});

describe('request log', () => {
    it('logs the request, response, asserts, captures and a summary', () => {
        const text = formatRun(run(), 'api.hurl');
        assert.match(text, /^━━━ api\.hurl · /);
        assert.match(text, /^> GET http:\/\/x\/users {4}\(line 1\)$/m);
        assert.match(text, /^> Accept: \*\/\*$/m);
        assert.match(text, /^< HTTP\/1\.1 200$/m);
        assert.match(text, /^< Content-Type: application\/json$/m);
        assert.match(text, /\{\n {2}"a": 1\n\}/, 'JSON bodies are pretty-printed');
        // Hurl checks `HTTP 200` twice (version, status): it is one assert in the log.
        assert.strictEqual(text.match(/✓ assert, line 3/g)?.length, 1);
        assert.match(text, /✗ assert, line 4: actual: 1/);
        assert.match(text, /⇢ captured id = 42/);
        assert.match(text, /✗ 1 request, 1 failed, 12 ms/);
    });

    it('can leave out headers and bodies', () => {
        const text = formatRun(run(), 'api.hurl', { headers: false, bodies: false });
        assert.doesNotMatch(text, /Accept/);
        assert.doesNotMatch(text, /"a"/);
    });

    it('cuts long bodies', () => {
        const r = run();
        r.files[0].entries[0].calls[0].response.bodyText = 'x'.repeat(MAX_BODY + 10);
        r.files[0].entries[0].calls[0].response.headers = [];
        assert.match(formatRun(r, 'a'), /… \(10 more characters/);
    });

    it('cuts a body after bodyLines lines, and logs it whole with 0', () => {
        const r = run();
        r.files[0].entries[0].calls[0].response.bodyText = JSON.stringify({ items: Array.from({ length: 30 }, (_, i) => i) });
        r.files[0].entries[0].calls[0].response.headers = [{ name: 'Content-Type', value: 'application/json' }];
        const cut = formatRun(r, 'a', { bodyLines: 5 });
        assert.match(cut, /\n {4}2,\n… 29 more lines \(the response viewer shows all of it/);
        assert.doesNotMatch(cut, /\n {4}29\n/);
        assert.match(formatRun(r, 'a', { bodyLines: 0 }), /\n {4}29\n/);
    });

    it('reports a run that did not start, with Hurl\'s error', () => {
        const text = formatRun(run({ files: [], exitCode: 2, stderr: 'error: Parsing error\n  --> api.hurl:1:1' }), 'api.hurl');
        assert.match(text, /error: Parsing error/);
        assert.match(text, /✗ Nothing ran \(exit code 2\)/);
        assert.deepStrictEqual(summarize(run({ files: [] })), { requests: 0, failed: 0, time: 0 });
    });
    it('does not count a skipped request as failed', () => {
        const skipped = { line: 5, calls: [], captures: [], asserts: [], time: 0, skipped: 'feature off' };
        const sent = { line: 1, calls: [], captures: [], asserts: [{ line: 2, success: false }], time: 3 };
        assert.deepStrictEqual(summarize(run({ files: [{ entries: [skipped, sent] }] })), { requests: 2, failed: 1, time: 3 });
    });
});

describe('run problems', () => {
    it('reads each error block with its location and details', () => {
        const stderr = [
            'error: Assert failure',
            '  --> api.hurl:4:1',
            '   |',
            '   | GET http://localhost:8000/',
            ' 4 | jsonpath "$.a" == 2',
            '   |   actual:   int <1>',
            '   |   expected: int <2>',
            '   |',
            '',
            'error: HTTP connection',
            '  --> api.hurl:7:5',
            '   |',
            ' 7 | GET http://localhost:1/',
            '   |     ^^^^^^^^^^^^^^^^^^ (7) Failed to connect to localhost port 1',
            '   |'
        ].join('\n');
        const problems = parseProblems(stderr);
        assert.deepStrictEqual(problems.map((p) => [p.line, p.column]), [[3, 0], [6, 4]]);
        assert.strictEqual(problems[0].message, 'Assert failure\nactual:   int <1>\nexpected: int <2>');
        assert.match(problems[1].message, /^HTTP connection\n\^+ \(7\) Failed to connect/);
    });

    it('falls back to failed asserts from the JSON result', () => {
        const problems = runProblems(run());
        assert.deepStrictEqual(problems, [{ line: 3, column: 0, message: 'actual: 1' }]);
    });

    it('drops the failed attempts of a request that passed after retries, or was skipped', () => {
        const attempt = (line: number) => ['error: Assert status code', `  --> a.hurl:${line}:6`, '   |', `${line} | HTTP 200`, '   |      ^^^ actual value is <503>', '   |'];
        const stderr = [...attempt(3), ...attempt(3), ...attempt(9), ...attempt(14)].join('\n');
        const entry = (line: number, more: object) => ({ line, calls: [{}], captures: [], asserts: [{ line: line + 1, success: true }], time: 0, ...more });
        const problems = runProblems({
            file: 'a.hurl', exitCode: 1, stderr, finishedAt: new Date(),
            files: [{ entries: [
                entry(2, { retries: 2 }),
                entry(8, { skipped: 'onError: skip', calls: [] }),
                entry(13, { retries: 2, asserts: [{ line: 14, success: false, message: 'actual value is <503>' }] })
            ] as unknown as LogEntry[] }]
        });
        assert.deepStrictEqual(problems.map((p) => p.line + 1), [14], 'only the request that still fails');
    });

    it('has no problem for a request onError retried and then skipped', () => {
        const attempt = ['error: Assert status code', '  --> a.hurl:3:6', '   |', ' 3 | HTTP 200', '   |      ^^^ actual value is <503>', '   |'];
        const problems = runProblems({
            file: 'a.hurl', exitCode: 0, stderr: [...attempt, ...attempt, ...attempt].join('\n'), finishedAt: new Date(),
            files: [{ entries: [{
                line: 2, calls: [{}], captures: [], time: 0, retries: 2, skipped: 'skipped by onError',
                asserts: [{ line: 3, success: true }, { line: 3, success: false, message: 'Assert status code' }]
            }] as unknown as LogEntry[] }]
        });
        assert.deepStrictEqual(problems, []);
    });

    it('reads retry: blocks as retried attempts, not problems', () => {
        const block = (label: string) => [`${label}: Assert status code`, '  --> a.hurl:3:6', '   |', ' 3 | HTTP 200', '   |      ^^^ actual value is <503>', '   |'];
        const stderr = [...block('error'), ...block('retry'), ...block('retry')].join('\n');
        assert.deepStrictEqual(parseProblems(stderr).map((p) => p.line + 1), [3]);
        assert.deepStrictEqual(parseProblems(block('retry').join('\n')), []);
    });

    it('keeps failures in a file a script ran apart from the file that was run', () => {
        const stderr = ['error: Undefined variable', '  --> /w/helpers/_login.hurl:3:18', '   |', ' 3 | secret: {{S}}', '   |            ^ you must set the variable S', '   |', '',
            'error: Hook failed', '  --> flows/a.hurl:1', "   | login.js: test '_login.hurl' failed"].join('\n');
        const problems = runProblems({ file: '/w/flows/a.hurl', exitCode: 4, stderr, files: [], finishedAt: new Date() });
        assert.deepStrictEqual(problems.map((p) => [p.file, p.line]), [[undefined, 0], ['/w/helpers/_login.hurl', 2]]);
    });

    it('explains a URL that needs encoding', () => {
        const stderr = ['error: HTTP connection', '  --> a.hurl:1:5', '   |', '   | GET {{host}}/pets?b={{user}}', '   |     ^^^^^^^^^^^^^^^^^^^^^^^^^ (3) URL rejected: Malformed input to a URL function', '   |'].join('\n');
        const [p] = parseProblems(stderr);
        assert.match(p.message, /Move the query parameters to \[Query\]/);
        assert.strictEqual(explainError('Assert status code'), 'Assert status code');
    });
});

describe('long bodies in the log', () => {
    const run = (bodyText: string) => ({
        file: 'a.hurl', exitCode: 0, stderr: '', finishedAt: new Date(0),
        files: [{ entries: [{ line: 1, captures: [], asserts: [], time: 1, calls: [{
            request: { method: 'GET', url: 'http://a', headers: [] },
            response: { http_version: 'HTTP/1.1', status: 200, headers: [{ name: 'content-type', value: 'application/json' }], bodyText }
        }] }] }]
    });

    it('cuts long lines too when it cuts lines', () => {
        const text = JSON.stringify(Array.from({ length: 100 }, () => 'x'.repeat(100000)));
        assert.ok(formatRun(run(text), 'a', { bodyLines: 20 }).length < 2 * MAX_BODY);
    });

    it('shows long numbers as they came', () => {
        assert.match(formatRun(run('{"id":12345678901234567890}'), 'a'), /12345678901234567890/);
    });
});
