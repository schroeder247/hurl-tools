import * as assert from 'assert';
import * as path from 'path';
import type { HurlEntryResult } from '../run';
import { applyRun, cachedRun, cacheSource, runOutcome } from '../runResults';

const entry = (line: number, ok = true): HurlEntryResult => ({
    index: line,
    line,
    calls: [{ request: { method: 'GET', url: 'http://x', headers: [] }, response: { http_version: '', status: ok ? 200 : 500, headers: [] }, timings: {} }],
    captures: [],
    asserts: [{ line, success: ok }],
    time: 1,
    curl_cmd: ''
});

describe('run results', () => {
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
