import * as assert from 'assert';
import * as path from 'path';
import { hookScriptBase, hookTemplate, isValidSecretName, JSCONFIG, missingSecrets, parseDotenv, parseSettings, projectLocation, projectTypes, proxyEnvFrom, secretEnv } from '../project';

describe('project settings', () => {
    it('reads profiles and required secrets', () => {
        const s = parseSettings(JSON.stringify({ profiles: { dev: {}, prod: {} }, variables: { requiredSecrets: ['API_KEY', 'bad name', 3] } }));
        assert.deepStrictEqual(s.profiles, ['dev', 'prod']);
        assert.deepStrictEqual(s.requiredSecrets, ['API_KEY']);
    });

    it('tolerates invalid JSON', () => {
        assert.deepStrictEqual(parseSettings('{ nope'), { profiles: [], requiredSecrets: [] });
    });
});

describe('secrets', () => {
    it('validates names', () => {
        assert.ok(isValidSecretName('api_key'));
        assert.ok(isValidSecretName('X-Token'));
        assert.ok(!isValidSecretName('1abc'));
        assert.ok(!isValidSecretName('a b'));
    });

    it('maps secrets to HURL_SECRET_ variables', () => {
        assert.deepStrictEqual(secretEnv({ token: 'abc', 'bad name': 'x' }), { HURL_SECRET_token: 'abc' });
    });

    it('lists missing required secrets', () => {
        assert.deepStrictEqual(missingSecrets(['a', 'b'], { a: '' }), ['b']);
    });
});

describe('project location', () => {
    it('uses the folder or a subfolder of it', () => {
        assert.strictEqual(projectLocation('/repo', undefined), '/repo');
        assert.strictEqual(projectLocation('/repo', ' /api-tests/ '), path.join('/repo', 'api-tests'));
    });
});

describe('script types', () => {
    it('lists variable names with their types and secret names', () => {
        const d = projectTypes({ host: 'http://x', id: '42', on: true }, ['B', 'A']);
        assert.ok(d.includes('"host": string;'));
        assert.ok(d.includes('"id": string | number;'));
        assert.ok(d.includes('"on": boolean;'));
        assert.ok(d.includes('type HurlProjectSecretName = "A" | "B";'));
    });

    it('falls back to any secret name when none are declared', () => {
        assert.ok(projectTypes({}, []).includes('type HurlProjectSecretName = string;'));
    });

    it('parses dotenv files', () => {
        assert.deepStrictEqual(parseDotenv('# c\nhost=http://x\nname="Ada"\nbad\n'), { host: 'http://x', name: 'Ada' });
    });

    it('writes hook templates and a jsconfig that checks scripts', () => {
        assert.ok(hookTemplate('before').includes('export function before('));
        assert.ok(hookTemplate('after').includes('@param {HurlAfterContext}'));
        assert.strictEqual(JSON.parse(JSCONFIG).compilerOptions.checkJs, true);
    });
});

describe('proxy environment', () => {
    it('passes the VS Code proxy and no-proxy list to Hurl', () => {
        const env = proxyEnvFrom({ proxy: 'http://proxy.corp:8080', noProxy: ['localhost', ' .corp '] }, {});
        assert.deepStrictEqual(env, {
            HTTPS_PROXY: 'http://proxy.corp:8080',
            HTTP_PROXY: 'http://proxy.corp:8080',
            http_proxy: 'http://proxy.corp:8080',
            NO_PROXY: 'localhost,.corp'
        });
    });

    it('keeps a proxy already set in the environment', () => {
        assert.deepStrictEqual(proxyEnvFrom({ proxy: 'http://a:1' }, { https_proxy: 'http://b:2' }), {});
        assert.deepStrictEqual(proxyEnvFrom({ proxy: '' }, {}), {});
    });
});

describe('hookScriptBase', () => {
    it('uses # @name, else the file name and request number, never the URL', () => {
        const text = 'GET https://x/basic-auth/alice/s3cret\nHTTP 200\n\n# @name login\nPOST https://x/login\n';
        assert.strictEqual(hookScriptBase(text, { index: 1, line: 0 }, 'auth-and-forms'), 'auth-and-forms-1');
        assert.strictEqual(hookScriptBase(text, { index: 2, line: 4 }, 'auth-and-forms'), 'login');
    });
});
