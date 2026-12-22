import * as assert from 'assert';
import { parseJson } from '../json';
import { responseAssert, valueAtPath } from '../responseQuery';
import { certDate, certValidity, jsonTree, renderResponseHtml } from '../responseView';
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

describe('numbers and keys in the tree', () => {
    it('shows long numbers as they came and escapes backslashes in paths', () => {
        const html = jsonTree(parseJson('{"id":12345678901234567890,"a\\\\b":1}'), '$');
        assert.match(html, /class="num">12345678901234567890</);
        assert.ok(html.includes(`title="$[&#39;a\\\\b&#39;]"`) || html.includes(`title="$['a\\\\b']"`), html);
        assert.strictEqual(valueAtPath({ 'a\\b': { "c'd": 7 } }, "$['a\\\\b']['c\\'d']"), 7);
        assert.strictEqual(responseAssert({ jsonPath: '$.id', value: '12345678901234567890' }), 'jsonpath "$.id" == 12345678901234567890');
    });
});
