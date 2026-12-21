import * as assert from 'assert';
import { tidyImportedCurl } from '../curlTidy';

const converted = [
    'GET https://api.acme.dev/v1/users?limit=2',
    'Accept: application/json',
    '[Options]',
    'location: true',
    '',
    'POST https://api.acme.dev/v1/users',
    'Content-Type: application/json',
    '[Options]',
    'location: true',
    'insecure: true',
    '```json',
    '{"name":"GET https://api.acme.dev"}',
    '```',
    ''
].join('\n');

describe('Paste cURL as Hurl', () => {
    it("uses the project's base URL variable, drops options settings already set, adds a response line", () => {
        const out = tidyImportedCurl(converted, { urls: { host: 'https://api.acme.dev/', api: 'https://api.acme.dev/v1' }, followsRedirects: true });
        assert.strictEqual(out, [
            'GET {{api}}/users?limit=2',
            'Accept: application/json',
            'HTTP 200',
            '',
            'POST {{api}}/users',
            'Content-Type: application/json',
            '[Options]',
            'insecure: true',
            '```json',
            '{"name":"GET https://api.acme.dev"}',
            '```',
            'HTTP *',
            ''
        ].join('\n'));
    });

    it('keeps what the project does not cover', () => {
        const out = tidyImportedCurl('GET https://other.dev/x\n[Options]\nlocation: true\n', { urls: { host: 'https://api.acme.dev' }, followsRedirects: false });
        assert.strictEqual(out, 'GET https://other.dev/x\n[Options]\nlocation: true\nHTTP 200\n');
        // A host that only starts the same way is not the same host.
        assert.match(tidyImportedCurl('GET https://api.acme.dev.evil/x\n', { urls: { host: 'https://api.acme.dev' }, followsRedirects: true }), /^GET https:\/\/api\.acme\.dev\.evil\/x$/m);
        // A response line already there stays the only one.
        assert.strictEqual(tidyImportedCurl('GET https://a.dev\nHTTP 404\n', { urls: {}, followsRedirects: true }), 'GET https://a.dev\nHTTP 404\n');
    });
});
