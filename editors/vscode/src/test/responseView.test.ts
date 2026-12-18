import * as assert from 'assert';
import { certDate, certValidity, jsonTree, renderResponseHtml } from '../responseView';
import { responseAssert } from '../responseQuery';
import type { HurlCall, HurlEntryResult } from '../run';

const assets = { cspSource: 'csp', codiconsUri: 'codicons.css' };

const call = (method: string, url: string, status: number, headers: [string, string][] = [], extra: Partial<HurlCall['response']> = {}): HurlCall => ({
    request: { method, url, headers: [] },
    response: { http_version: 'HTTP/1.1', status, headers: headers.map(([name, value]) => ({ name, value })), bodyText: '', ...extra },
    timings: {}
});

const entry = (calls: HurlCall[]): HurlEntryResult => ({ index: 1, line: 1, calls, captures: [], asserts: [], time: 3, curl_cmd: 'curl x' });

const page = (calls: HurlCall[]) => renderResponseHtml(assets, { file: '/w/a.hurl', line: 1, result: entry(calls), pinned: false, source: '' });

const CERT = {
    subject: 'CN=api.example.com,O=Acme',
    issuer: "C=US,O=Let's Encrypt,CN=R11",
    start_date: '2026-10-01 00:00:00 UTC',
    expire_date: '2026-12-30 00:00:00 UTC',
    serial_number: '04:aa:<b>',
    subject_alt_name: 'DNS:api.example.com, DNS:www.example.com',
    value: '-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----'
};

describe('response viewer: redirects and TLS', () => {
    it('reads Hurl certificate dates', () => {
        assert.strictEqual(certDate('2026-12-30 08:29:52 UTC')?.toISOString(), '2026-12-30T08:29:52.000Z');
        assert.strictEqual(certDate('soon'), undefined);
        assert.strictEqual(certDate(undefined), undefined);
    });

    it('says how long a certificate stays valid', () => {
        const now = new Date('2026-12-18T00:00:00Z');
        assert.deepStrictEqual(certValidity(CERT, now), { level: 'warn', text: 'Expires in 12 days' });
        assert.deepStrictEqual(certValidity({ ...CERT, expire_date: '2027-06-01 00:00:00 UTC' }, now)?.level, 'ok');
        assert.deepStrictEqual(certValidity({ ...CERT, expire_date: '2026-12-17 00:00:00 UTC' }, now), { level: 'ko', text: 'Expired 1 day ago' });
        assert.deepStrictEqual(certValidity({ ...CERT, start_date: '2027-01-01 00:00:00 UTC', expire_date: '2027-06-01 00:00:00 UTC' }, now)?.level, 'ko');
        assert.strictEqual(certValidity({ subject: 'CN=x' }, now), undefined);
    });

    it('shows the redirect chain when Hurl followed redirects', () => {
        const html = page([
            call('GET', 'http://x/start', 301, [['Location', '/middle']]),
            call('GET', 'http://x/middle', 302, [['Location', 'https://y/end?<a>']]),
            call('GET', 'https://y/end?<a>', 200)
        ]);
        assert.match(html, /data-tab="redirects">Redirects<span class="badge">2<\/span>/);
        assert.match(html, /2 redirects/);
        assert.strictEqual((html.match(/class="hop( last)?"/g) ?? []).length, 3);
        assert.match(html, /Location: \/middle/);
        assert.match(html, /301 Moved Permanently/);
        // URLs and headers are escaped.
        assert.ok(!html.includes('?<a>'));
    });

    it('has no Redirects or TLS tab for one plain HTTP call', () => {
        const html = page([call('GET', 'http://x/a', 200)]);
        assert.ok(!html.includes('data-tab="redirects"'));
        assert.ok(!html.includes('data-tab="tls"'));
    });

    it('shows the TLS certificate, escaped', () => {
        const html = page([call('GET', 'https://api.example.com/', 200, [], { certificate: CERT })]);
        assert.match(html, /data-tab="tls">TLS</);
        assert.match(html, /<div class="cert-cn">api\.example\.com<\/div>/);
        assert.match(html, /Issued by R11/);
        assert.match(html, /<span class="tag">DNS:www\.example\.com<\/span>/);
        assert.match(html, /BEGIN CERTIFICATE/);
        assert.ok(html.includes('04:aa:&lt;b&gt;'));
        assert.ok(!html.includes('04:aa:<b>'));
    });
});

describe('JSON tree context menu', () => {
    // VS Code merges an element's data-vscode-context with its ancestors' (the element's
    // own keys win), so a leaf's context is every context on the way down, merged.
    const contexts = (html: string): Record<string, unknown>[] => {
        const out: Record<string, unknown>[] = [];
        const stack: Record<string, unknown>[] = [];
        const unesc = (s: string) => s.replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&');
        for (const m of html.matchAll(/<(\/?)(details|span)([^>]*)>/g)) {
            if (m[1]) {
                stack.pop();
                continue;
            }
            const own = /data-vscode-context="([^"]*)"/.exec(m[3]);
            const merged = { ...(stack[stack.length - 1] ?? {}), ...(own ? JSON.parse(unesc(own[1])) : {}) };
            stack.push(merged);
            if (own) {
                out.push(merged);
            }
        }
        return out;
    };

    it('asserts the value of a leaf inside an object or a list, not its parent', () => {
        const all = contexts(jsonTree({ value: [{ UserName: 'russellwhyte', tags: ['a', 'b'] }] }, '$'));
        const at = (p: string) => all.find((c) => c.jsonPath === p) as Parameters<typeof responseAssert>[0];
        assert.strictEqual(responseAssert(at('$.value[0].UserName')), 'jsonpath "$.value[0].UserName" == "russellwhyte"');
        assert.strictEqual(responseAssert(at('$.value[0].tags[1]')), 'jsonpath "$.value[0].tags[1]" == "b"');
        assert.strictEqual(responseAssert(at('$.value[0].tags')), 'jsonpath "$.value[0].tags" count == 2');
        assert.strictEqual(responseAssert(at('$.value[0]')), 'jsonpath "$.value[0]" exists');
    });
});
