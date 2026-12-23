import * as assert from 'assert';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { captureFile, capturesOf, cookieJarFile, curlImportContext, hookScriptBase, hookTemplate, isOldJsconfig, scriptPhase, isValidSecretName, JSCONFIG, missingSecrets, parseDotenv, parseSettings, profileFiles, profileSummary, projectLocation, projectTypes, proxyEnvFrom, secretEnv } from '../project';

describe('project settings', () => {
    it('reads profiles and required secrets', () => {
        const s = parseSettings(JSON.stringify({ profiles: { dev: {}, prod: {} }, variables: { requiredSecrets: ['API_KEY', 'bad name', 3] } }));
        assert.deepStrictEqual(s.profiles, ['dev', 'prod']);
        assert.deepStrictEqual(s.requiredSecrets, ['API_KEY']);
    });

    it('reads JSONC like VS Code settings: comments, trailing commas, a byte order mark', () => {
        const text = '\uFEFF{\n  // profiles\n  "profiles": { "dev": {}, /* later */ },\n  "variables": { "requiredSecrets": ["TOKEN",], },\n}\n';
        const s = parseSettings(text);
        assert.deepStrictEqual(s.profiles, ['dev']);
        assert.deepStrictEqual(s.requiredSecrets, ['TOKEN']);
    });

    it('counts secrets that auth reads as required, at the top and in profiles', () => {
        const s = parseSettings(JSON.stringify({
            auth: { method: 'apiKey', in: 'header', name: 'X-Key', value: { secret: 'demo_key' } },
            profiles: {
                prod: { auth: { method: 'jwt', secret: { secret: 'jwt_key' }, claims: { sub: 'me' } } },
                dev: {}
            },
            variables: { requiredSecrets: ['demo_key', 'other'] }
        }));
        assert.deepStrictEqual(s.requiredSecrets.sort(), ['demo_key', 'jwt_key', 'other']);
    });

    it('tolerates invalid JSON', () => {
        assert.deepStrictEqual(parseSettings('{ nope'), { profiles: [], requiredSecrets: [] });
    });
});

describe('what Paste cURL fits a request to', () => {
    it('follows redirects only when settings turn them on, as Hurl does', () => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-curl-'));
        try {
            fs.mkdirSync(path.join(root, '.hurl'));
            const follows = (settings?: object) => {
                if (settings) {
                    fs.writeFileSync(path.join(root, '.hurl', 'settings.json'), JSON.stringify(settings));
                }
                return curlImportContext(root).followsRedirects;
            };
            assert.strictEqual(follows(), false);
            assert.strictEqual(follows({ http: { maxTime: 30 } }), false);
            assert.strictEqual(follows({ http: { location: false } }), false);
            assert.strictEqual(follows({ http: { location: true } }), true);
            assert.strictEqual(follows({ http: { locationTrusted: true } }), true);
        } finally {
            fs.rmSync(root, { recursive: true, force: true });
        }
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
        assert.deepStrictEqual(parseDotenv('export token=t1\nlone="\n'), { token: 't1', lone: '"' });
    });

    it('writes hook templates and a jsconfig that checks scripts', () => {
        // When an existing script runs, for attaching it to another request.
        assert.strictEqual(scriptPhase('export async function after(ctx) {}', 'x.js'), 'after');
        assert.strictEqual(scriptPhase('export function before() {}\nexport function after() {}', 'x.js'), 'before');
        assert.strictEqual(scriptPhase('vars.set("a", 1);', 'login.onError.js'), 'onError');
        assert.strictEqual(scriptPhase('if (event.canRetry) retry();', 'x.js'), 'onError');
        assert.strictEqual(scriptPhase('test("ok", () => expect(response.status).toBe(200));', 'x.js'), 'after');
        assert.strictEqual(scriptPhase('// reads the response later\nvars.set("a", 1);', 'x.js'), undefined);
        assert.strictEqual(scriptPhase('export const helper = 1;', 'x.js'), undefined);
        // New scripts are plain code: no export, no JSDoc line.
        for (const phase of ['before', 'after', 'onError'] as const) {
            assert.doesNotMatch(hookTemplate(phase), /export|@param/);
        }
        assert.match(hookTemplate('after'), /test\("responds with 2xx"/);
        assert.match(hookTemplate('onError'), /retry\(\)/);
        assert.strictEqual(JSON.parse(JSCONFIG).compilerOptions.moduleDetection, 'force');
        const old = JSON.parse(JSCONFIG);
        delete old.compilerOptions.moduleDetection;
        assert.ok(isOldJsconfig(JSON.stringify(old, null, 2)));
        assert.ok(!isOldJsconfig(JSCONFIG));
        assert.ok(!isOldJsconfig('{"compilerOptions": {"checkJs": false}}'));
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

describe('profileSummary', () => {
    it('says what a profile changes, with URL values only', () => {
        assert.strictEqual(
            profileSummary({ variables: { host: 'http://localhost:3000', token: 'abc' }, insecure: true, http: { proxy: 'http://p:8080', location: false } }),
            'host → http://localhost:3000, token, insecure, http.proxy, no http.location'
        );
        assert.strictEqual(profileSummary({}), '');
        assert.strictEqual(profileSummary(undefined), '');
    });
});

describe('captureFile', () => {
    it('gives each profile a file of its own, named as the runner names it', () => {
        for (const [profile, file] of [
            ['', '.env.cache'],
            ['dev', '.env.cache.dev'],
            ['staging eu', '.env.cache.staging%20eu'],
            ['a%20b', '.env.cache.a%2520b'],
            ['é', '.env.cache.%C3%A9'],
            ['../../etc/x', '.env.cache...%2F..%2Fetc%2Fx']
        ]) {
            assert.strictEqual(captureFile(profile), file);
            assert.strictEqual(capturesOf(file), profile);
        }
        assert.strictEqual(captureFile(undefined), '.env.cache');
        assert.strictEqual(cookieJarFile(undefined), 'cookies.txt');
        assert.deepStrictEqual(profileFiles('a b'), ['.env.cache.a%20b', 'cache/cookies.a%20b.txt', 'cache/cookies.a%20b.origins']);
        assert.strictEqual(capturesOf('.env.cached'), undefined);
        assert.strictEqual(capturesOf('.env.local'), undefined);
    });
});
