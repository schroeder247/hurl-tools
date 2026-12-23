import * as assert from 'assert';
import * as path from 'path';
import type { HurlEntryResult } from '../run';
import { applyRun, cachedRun, cacheSource, followRequests, movedResult, requestLineNow, requestText, runOutcome, sameRequest, settleRetries } from '../runResults';

const entry = (line: number, ok = true): HurlEntryResult => ({
    index: line,
    line,
    calls: [{ request: { method: 'GET', url: 'http://x', headers: [] }, response: { http_version: '', status: ok ? 200 : 500, headers: [] }, timings: {} }],
    captures: [],
    asserts: [{ line, success: ok }],
    time: 1,
    curl_cmd: ''
});

const sent = (line: number, method: string, url: string): HurlEntryResult => {
    const e = entry(line);
    e.calls[0].request = { method, url, headers: [] };
    return e;
};

describe('run results', () => {
    it('finds the same request in a run made before the file was edited', () => {
        const old = [sent(1, 'GET', 'http://x/a?p=1'), sent(4, 'DELETE', 'http://x/b')];
        assert.strictEqual(sameRequest(old, sent(4, 'GET', 'http://x/a?p=2'))?.line, 1);
        assert.strictEqual(sameRequest(old, sent(9, 'DELETE', 'http://x/b'))?.line, 4);
        assert.strictEqual(sameRequest(old, sent(1, 'POST', 'http://x/c')), undefined);
        // The URL of a request that was edited in place.
        assert.strictEqual(sameRequest(old, sent(1, 'GET', 'http://x/a2'))?.line, 1);
    });

    it('never takes another request for a recorded one', () => {
        const file = 'DELETE {{host}}/users/1\n\nGET {{host}}/users/{{id}}?all=1\nHTTP 200\n';
        assert.strictEqual(requestLineNow(file, sent(1, 'GET', 'http://x/users/7')), 3);
        assert.strictEqual(requestLineNow(file, sent(1, 'POST', 'http://x/users/7')), undefined);
        assert.strictEqual(requestLineNow(file, sent(3, 'GET', 'http://x/set-by-a-hook')), 3);
        assert.strictEqual(requestLineNow(file, { ...entry(3), calls: [] }), 3);
        assert.strictEqual(requestLineNow(file, { ...entry(2), calls: [] }), undefined);
    });

    it('drops older results of requests a whole-file run did not reach', () => {
        const latest = new Map([1, 4, 7].map((l) => [l, entry(l)]));
        applyRun(latest, { ran: {} }, [entry(1), entry(4, false)]);
        assert.deepStrictEqual([...latest.keys()].sort(), [1, 4]);
        assert.strictEqual(latest.get(4)?.asserts[0].success, false);
    });

    it('keeps the requests a single-request or up-to-a-line run was not asked for', () => {
        const latest = new Map([1, 4, 7].map((l) => [l, entry(l)]));
        applyRun(latest, { ran: { atLine: 4 } }, [entry(4, false)]);
        assert.deepStrictEqual([...latest.keys()].sort(), [1, 4, 7]);
        applyRun(latest, { ran: { toLine: 5 } }, [entry(1)]);
        assert.deepStrictEqual([...latest.keys()].sort(), [1, 7]);
        // A result recorded without what it ran (older callers) only adds.
        applyRun(latest, {}, [entry(4)]);
        assert.deepStrictEqual([...latest.keys()].sort((a, b) => a - b), [1, 4, 7]);
    });

    it('reads a cache file written by a run outside the editor', () => {
        const root = path.join(path.sep, 'w', 'api');
        const cache = path.join(root, '.hurl', 'cache', 'users', 'list.hurl.json');
        assert.deepStrictEqual(cacheSource(cache), { root, source: path.join(root, 'users', 'list.hurl') });
        assert.strictEqual(cacheSource(path.join(root, '.hurl', 'cache', 'x.json')), undefined);
        assert.strictEqual(cacheSource(path.join(root, '.hurl', 'cache', '.hurl', 'cache', 'mcp', 'draft.hurl.json')), undefined);

        const run = cachedRun(path.join(root, 'a.hurl'), {
            time_ms: 9,
            entries: [
                { index: 1, line: 1, request: 'GET http://x/1', success: true, status: 200, time_ms: 4, asserts: [{ line: 2, success: true }], captures: [] },
                { index: 2, line: 5, request: 'GET http://x/2', success: false, status: 404, time_ms: 5, asserts: [{ line: 6, success: false, message: 'actual 404' }], captures: [] }
            ]
        });
        assert.strictEqual(run.outside, true);
        assert.deepStrictEqual(run.ran, {});
        assert.strictEqual(run.exitCode, 4);
        assert.strictEqual(run.files[0].filename, 'a.hurl');
        assert.deepStrictEqual(run.files[0].entries.map((e) => [e.line, e.calls[0]?.response.status]), [[1, 200], [5, 404]]);
    });

    it('says how each run went, for Compare Runs', () => {
        assert.strictEqual(runOutcome([entry(1), entry(4)]), '$(pass) 2 requests, all passed');
        assert.strictEqual(runOutcome([entry(1), entry(4, false)]), '$(error) 1 of 2 failed');
    });
});

describe('settleRetries', () => {
    const tries = (index: number, line: number, ...oks: boolean[]) => oks.map((ok) => ({ ...entry(line, ok), index }));

    it('counts the failed tries of a polled request on its last result', () => {
        const text = 'GET http://x/a\nHTTP 200\n\nGET http://x/b\n[Options]\nretry: 5\nHTTP 200\n';
        const settled = settleRetries([...tries(1, 1, true), ...tries(2, 4, false, false, true)], text);
        assert.deepStrictEqual(settled.map((e) => [e.line, e.retries, e.asserts[0].success]), [[1, undefined, true], [4, 2, true]]);
        // A poll that never got there is one failed request.
        const failed = settleRetries(tries(2, 4, false, false, false), text);
        assert.deepStrictEqual(failed.map((e) => [e.retries, e.asserts[0].success]), [[2, false]]);
    });

    it('keeps every round of a repeated request', () => {
        const text = 'GET http://x/a\n[Options]\nrepeat: 3\nHTTP 200\n';
        assert.strictEqual(settleRetries(tries(1, 1, true, false, true), text).length, 3);
        assert.strictEqual(settleRetries(tries(1, 1, true, true, true)).length, 3);
    });

    it('adds to the retries an onError handler made, and leaves other requests alone', () => {
        const list = [...tries(1, 1, false), { ...entry(1), index: 1, retries: 2 }, ...tries(2, 4, false), ...tries(3, 7, true)];
        assert.deepStrictEqual(settleRetries(list).map((e) => [e.index, (e as { retries?: number }).retries]), [[1, 3], [2, undefined], [3, undefined]]);
    });
});

describe('followRequests', () => {
    const file = '# top\nGET http://a/1\nHTTP 200\n\nGET http://a/2\nHTTP 200\n\nGET http://a/3\nHTTP 200\n';
    const follow = (after: string) => Object.fromEntries(followRequests(file, after));

    it('moves with lines added and removed', () => {
        assert.deepStrictEqual(follow(`# more\n${file}`), { 2: 3, 5: 6, 8: 9 });
        assert.deepStrictEqual(follow(file.replace('HTTP 200\n\nGET http://a/2', 'HTTP 200\n[Asserts]\nstatus == 200\n\nGET http://a/2')), { 2: 2, 5: 7, 8: 10 });
    });

    it('drops requests that are deleted and keeps one whose line is edited', () => {
        assert.deepStrictEqual(follow(file.replace('GET http://a/2\nHTTP 200\n\n', '')), { 2: 2, 8: 5 });
        assert.deepStrictEqual(follow(file.replace('a/2', 'a/two')), { 2: 2, 5: 5, 8: 8 });
    });

    it('finds requests again in a file that was rewritten or reordered', () => {
        const [one, two, three] = ['GET http://a/1\nHTTP 201', 'GET http://a/2\nHTTP 201', 'GET http://a/3\nHTTP 201'];
        assert.deepStrictEqual(follow(`${three}\n\n${one}\n\n${two}\n`), { 2: 4, 5: 7, 8: 1 });
        assert.deepStrictEqual(follow('```\n' + file), {});
    });

    it('moves asserts with their request, and tells what was sent', () => {
        const r = { index: 1, line: 2, calls: [], captures: [], asserts: [{ line: 3, success: true }], time: 1, curl_cmd: '' };
        assert.deepStrictEqual(movedResult(r, 5).asserts, [{ line: 6, success: true }]);
        assert.strictEqual(requestText(file, 5), 'GET http://a/2');
        assert.strictEqual(requestText(file, 6), undefined);
    });
});
