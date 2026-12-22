import * as assert from 'assert';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { Cookie, cookieFacts, cookieNote, cookiePartError, deleteArgs, setArgs, sortCookies } from '../cookiesModel';
import { logOf, readRecordedRun } from '../recordedRuns';
import { renderResponseHtml } from '../responseView';
import type { HurlEntryResult } from '../run';
import { buildLog, byText, FileLog, lineDiff, LogStep, logText, parseLog, requestRows, requestSides, resultRows, runLogOf, stepNotes } from '../runLog';
import { runLogHtml } from '../runLogView';

// What `hurl-tools run --json` printed for a file whose hooks sign a request (after running
// a login file), send one again and skip one.
const doc = JSON.parse(fs.readFileSync(path.join(__dirname, '../../src/test/fixtures/runlog/shop.json'), 'utf8'));
const shop = () => {
    const f = JSON.parse(JSON.stringify(doc.files[0])) as { entries: HurlEntryResult[]; log: FileLog };
    return { entries: f.entries, log: buildLog('/w/api/shop.hurl', '/w/api', f.log, f.entries) };
};
const step = (over: Partial<LogStep>): LogStep => ({ id: 1, file: 'a.hurl', index: 1, line: 1, attempt: 1, sent: [], ...over });

describe('run log', () => {
    it('has every step in order, also those a hook ran or a retry replaced', () => {
        const { log, entries } = shop();
        assert.deepStrictEqual(log.nodes.map((n) => [n.step.name, n.depth, n.entry?.calls.at(-1)?.response.status]), [
            ['order', 0, 200], ['login', 1, 200], ['flaky', 0, 503], ['flaky', 0, 200], ['maybe', 0, undefined]
        ]);
        assert.strictEqual(runLogOf(entries[0])?.id, 1);
        assert.strictEqual(runLogOf(entries[1])?.id, 4, 'the last try is the result');
        // Kept by the result's calls, so a result that moved still finds it.
        assert.strictEqual(runLogOf({ ...entries[1], line: 99 })?.id, 4);
    });

    it('tells what was written from what was put in, and by which line', () => {
        const [order, login, flaky, , maybe] = shop().log.nodes;
        const rows = requestRows(order.step).map((r) => `${r.op} ${r.what} ${r.name} ← ${byText(r.by)}`);
        assert.ok(rows.includes('  Header X-Written ← line 4'), rows.join('\n'));
        assert.ok(rows.includes('+ Header X-Signature ← sign.js:4'));
        assert.ok(rows.includes('~ Query page ← sign.js:6'));
        assert.ok(rows.includes('+ Header Authorization ← auth in settings.json'));
        assert.ok(rows.includes('+ Cookie sid ← set by _login.hurl#login'));
        assert.ok(!rows.some((r) => r.includes('User-Agent')), "Hurl's own headers are apart");
        assert.ok(resultRows(order).some((r) => r.what === 'Set variable' && r.name === 'token' && byText(r.by) === 'sign.js:2'));
        assert.deepStrictEqual(stepNotes(login.step).map((n) => `${n.text} ${byText(n.by!)}`), ['run by @before sign.js:1']);
        assert.deepStrictEqual(stepNotes(flaky.step).map((n) => n.text), ['sent again by']);
        assert.deepStrictEqual(stepNotes(maybe.step).map((n) => n.text), ['skipped by']);
        assert.strictEqual(byText({ kind: 'hand', earlier: true }), 'set by hand, in an earlier run');
    });

    it('compares the request as written with the one sent', () => {
        const { written, sent } = requestSides(shop().log.nodes[0].step);
        assert.match(written, /page: 1/);
        assert.match(written, /"qty": 1/);
        assert.ok(!/X-Signature|Authorization|tracking/.test(written));
        assert.match(sent, /page: 2/);
        assert.match(sent, /"qty": 5/);
        assert.match(sent, /X-Signature: 48aa/);
    });

    it('diffs lines, and gives up on what nobody would read', () => {
        assert.deepStrictEqual(lineDiff('{"a":1,"b":2}', '{"a":1,"b":3}')?.map((l) => l.op + l.text.trim()), [' {', ' "a": 1,', '-"b": 2', '+"b": 3', ' }']);
        assert.strictEqual(lineDiff('x\n'.repeat(500), 'y'), undefined);
    });

    it('reads as text', () => {
        const text = logText(shop().log);
        assert.match(text, /^1 order {2}POST .* 200/m);
        assert.match(text, /^ {4}↳ login .*run by @before sign\.js:1/m);
        assert.match(text, /~ Query page: 1 → 2 {3}← sign\.js:6/);
        assert.match(text, /5 maybe|3 maybe/);
        assert.match(text, /skipped by skip\.js:1/);
    });

    it('escapes what scripts and servers wrote', () => {
        const bad = '<img src=x onerror=alert(1)>';
        const by = { kind: 'script' as const, script: `${bad}.js`, line: 1 };
        const log = buildLog('/w/a.hurl', '/w', {
            steps: [step({
                name: bad,
                sent: [
                    { part: 'method', value: bad, op: 'written', by: { kind: 'file' } },
                    { part: 'url', value: bad, op: 'written', by: { kind: 'file' } },
                    { part: 'header', name: bad, value: bad, before: bad, op: 'changed', by },
                    { part: 'body', value: bad, before: `${bad}2`, op: 'changed', by }
                ],
                variables: [{ name: bad, value: bad, by }],
                effects: [{ what: 'variable', op: 'set', name: bad, value: { x: bad }, by }],
                calledBy: by, retriedBy: by, endedBy: by
            })]
        }, []);
        const html = runLogHtml(log, 1);
        assert.ok(html.includes('&lt;img'));
        assert.ok(!html.includes('<img'), html);
    });

    it('is a tab beside the body, on the step shown', () => {
        const { entries } = shop();
        const html = renderResponseHtml({ cspSource: 'c', codiconsUri: 'c.css' }, {
            file: '/w/api/shop.hurl', line: 12, result: entries[1], pinned: false, source: '', log: runLogOf(entries[1]), tab: 'log'
        } as Parameters<typeof renderResponseHtml>[1]);
        assert.match(html, /data-tab="body">.*?data-tab="log"/s);
        assert.strictEqual((html.match(/sign\.js:4/g) ?? []).length > 0, true);
    });

    it('reads a log with torn lines, and none from an empty file', () => {
        const line = JSON.stringify(step({}));
        assert.deepStrictEqual(parseLog(`${line}\n{"id":2,"se\n\n{"dropped":7}\n`), { steps: [step({})], dropped: 7 });
        assert.strictEqual(parseLog(''), undefined);
        assert.strictEqual(parseLog('null\n[]\n'), undefined);
    });

    it('is found again for a recorded run and for a cached result', () => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-log-'));
        try {
            const dir = path.join(root, '.hurl/history/a.hurl');
            fs.mkdirSync(dir, { recursive: true });
            fs.mkdirSync(path.join(root, '.hurl/history/bodies'));
            fs.writeFileSync(path.join(root, '.hurl/history/bodies/ab12.json'), '{"token":12345678901234567890}');
            const file = path.join(dir, '20261222-100000-000.json');
            fs.writeFileSync(file, JSON.stringify({ entries: [{ index: 1, line: 1, request: 'GET http://x/', status: 200, time_ms: 5, success: true, asserts: [], captures: [], response: { headers: [] } }] }));
            const nested = { index: 1, line: 1, time: 1, calls: [{ request: { method: 'GET', url: 'http://x/l', headers: [] }, response: { status: 201, headers: [], body_ref: 'ab12' }, timings: {} }] };
            fs.writeFileSync(file.replace('.json', '.log.jsonl'), [step({ result: 0 }), step({ id: 2, parent: 1, entry: nested as unknown as HurlEntryResult })].map((s) => JSON.stringify(s)).join('\n'));
            const [r] = readRecordedRun(root, file);
            const found = runLogOf(r);
            assert.strictEqual(found?.log.file, path.join(root, 'a.hurl'));
            assert.match(found!.log.nodes[1].entry!.calls[0].response.bodyText!, /12345678901234567890/);
            const cached = { ...r, calls: [...r.calls] };
            assert.strictEqual(logOf(path.join(root, 'a.hurl'), root, cached)?.id, 1);
            assert.strictEqual(logOf(path.join(root, 'a.hurl'), root, { ...cached, calls: [...r.calls], time: 77 }), undefined, 'another run');
        } finally {
            fs.rmSync(root, { recursive: true, force: true });
        }
    });
});

describe('cookies view', () => {
    const cookie = (over: Partial<Cookie>): Cookie => ({ domain: 'api.test', includeSubdomains: false, path: '/', secure: false, httpOnly: false, expires: 0, name: 'sid', value: 'v', expired: false, ...over });

    it('lists by domain, then name', () => {
        const list = sortCookies([cookie({ domain: 'b.test' }), cookie({ domain: '.a.test', name: 'z' }), cookie({ domain: 'a.test', name: 'b' })]);
        assert.deepStrictEqual(list.map((c) => c.domain + c.name), ['a.testb', '.a.testz', 'b.testsid']);
    });

    it('says what set a cookie, and only what is out of the ordinary', () => {
        assert.strictEqual(cookieNote(cookie({})), '');
        assert.strictEqual(cookieNote(cookie({ path: '/a', expired: true, by: { kind: 'script', script: 'sign.js', line: 3 } })), '/a · expired · sign.js:3');
        const facts = Object.fromEntries(cookieFacts(cookie({ domain: '.api.test', includeSubdomains: true, secure: true, by: { kind: 'response', from: '/w/l.hurl#login' } })));
        assert.strictEqual(facts['Sent to'], 'api.test/ and its subdomains, HTTPS only');
        assert.strictEqual(facts['Set by'], 'l.hurl#login');
    });

    it('never takes a cookie for an option, nor puts a value on the command line', () => {
        assert.deepStrictEqual(setArgs(cookie({ name: '--root' })), ['set', '--path', '/', '--', 'api.test', '--root', '-']);
        assert.deepStrictEqual(deleteArgs(cookie({ name: '-x' })).slice(-2), ['--', '-x']);
    });

    it('refuses what the jar can not hold', () => {
        assert.ok(cookiePartError('value', 'a;b'));
        assert.ok(cookiePartError('value', 'a\tb'));
        assert.ok(cookiePartError('name', 'a=b'));
        assert.ok(cookiePartError('name', ''));
        assert.ok(cookiePartError('domain', 'http://x'));
        assert.ok(cookiePartError('domain', '.'));
        assert.strictEqual(cookiePartError('value', ''), undefined);
        assert.strictEqual(cookiePartError('value', 'a=b "c" é'), undefined);
        assert.strictEqual(cookiePartError('domain', '.x.test'), undefined);
    });
});
