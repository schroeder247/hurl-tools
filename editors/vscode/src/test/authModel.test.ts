import * as assert from 'assert';
import { describeAuth, freeSecretName, isEndpoint, loopbackOrigin, replaceableSecrets, setAuth, timeLeft } from '../authModel';

describe('auth model', () => {
    it('finds the loopback redirect to forward over Remote SSH', () => {
        assert.strictEqual(loopbackOrigin('http://127.0.0.1:53111/callback'), 'http://127.0.0.1:53111');
        assert.strictEqual(loopbackOrigin('http://localhost:8400/cb?x=1'), 'http://localhost:8400');
        assert.strictEqual(loopbackOrigin('http://[::1]:9000/cb'), 'http://[::1]:9000');
        assert.strictEqual(loopbackOrigin('https://app.example.com/cb'), undefined);
        assert.strictEqual(loopbackOrigin('http://127.0.0.1/cb'), undefined);
        assert.strictEqual(loopbackOrigin('not a url'), undefined);
    });

    it('says how long a token has left', () => {
        assert.strictEqual(timeLeft(100, 70), '30s');
        assert.strictEqual(timeLeft(4000, 0), '1h');
        assert.strictEqual(timeLeft(0, 100), '0s');
        assert.strictEqual(timeLeft(200000, 0), '2d');
    });

    it('describes each state, asking to sign in only when a person must', () => {
        const valid = describeAuth({ method: 'oauth2', state: 'valid', flow: 'clientCredentials', expiresAt: 3600 + 120, definedIn: '/p/.hurl/settings.json' }, 120);
        assert.strictEqual(valid.text, '$(key) OAuth 2 · 1h');
        assert.ok(valid.tooltip.includes('Set in /p/.hurl/settings.json'));
        assert.ok(!valid.warning);
        const out = describeAuth({ method: 'oauth2', state: 'signedOut', interactive: true });
        assert.ok(out.warning && out.text.endsWith('sign in'));
        const cc = describeAuth({ method: 'oauth2', state: 'signedOut', interactive: false });
        assert.ok(!cc.warning && cc.tooltip.includes('next run'));
        assert.strictEqual(describeAuth({ method: 'apiKey', state: 'configured' }).text, '$(key) API key');
        assert.ok(describeAuth({ method: 'x', state: 'error', error: 'boom' }).warning);
    });

    it('picks a free secret name', () => {
        assert.strictEqual(freeSecretName('client_secret', []), 'client_secret');
        assert.strictEqual(freeSecretName('client_secret', ['client_secret', 'client_secret_2']), 'client_secret_3');
    });

    it('reuses a secret name only when nothing else reads it', () => {
        const text = JSON.stringify({
            auth: { method: 'oauth2', clientSecret: { secret: 'client_secret' } },
            profiles: { prod: { auth: { method: 'oauth2', clientSecret: { secret: 'client_secret_2' } } }, dev: { auth: { clientSecret: { secret: 'client_secret' } } } }
        });
        assert.deepStrictEqual(replaceableSecrets(text, 'prod'), ['client_secret_2']);
        assert.deepStrictEqual(replaceableSecrets(text), []);
        assert.deepStrictEqual(replaceableSecrets(text, 'new'), []);
        assert.deepStrictEqual(replaceableSecrets('{"auth":{"token":{"secret":"t"}}}'), ['t']);
    });

    it('takes whole URLs and variables as endpoints', () => {
        assert.ok(isEndpoint('https://login.example.com/token') && isEndpoint('{{auth_host}}/token'));
        assert.ok(!isEndpoint('https://') && !isEndpoint('login.example.com') && !isEndpoint(''));
    });

    it('leaves a file with a syntax error alone', () => {
        assert.throws(() => setAuth('{ "a": ', 'none'), /syntax error/);
    });

    it('writes auth at the project or a profile, keeping the rest', () => {
        const text = '{\n  // shared\n  "variables": { "inline": { "host": "x" } }\n}\n';
        const a = setAuth(text, { method: 'bearer', token: { secret: 't' } });
        assert.ok(a.includes('// shared') && a.includes('"auth"') && a.includes('"secret": "t"'));
        const p = setAuth(a, 'none', 'dev');
        assert.ok(/"profiles":\s*\{\s*"dev":\s*\{\s*"auth": "none"/.test(p), p);
        assert.ok(setAuth('', { method: 'basic' }).includes('"method": "basic"'));
    });
});
