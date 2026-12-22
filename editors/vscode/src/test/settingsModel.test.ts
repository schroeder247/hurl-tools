import * as assert from 'assert';
import { readSettingsJson } from '../projectEdit';
import { dropSetting, pathIn, putSetting, Setting, SettingsLayer, valueProblem } from '../settingsModel';

const setting = (over: Partial<Setting>): Setting =>
    ({ key: 'http.maxTime', path: ['http', 'maxTime'], title: 'Max time', section: 'http', kind: 'integer', description: '', set: [], ...over });
const layer = (over: Partial<SettingsLayer>): SettingsLayer => ({ level: 0, dir: '/p', file: '/p/.hurl/settings.json', active: true, ...over });

describe('settings page: values', () => {
    it('refuses what a run could not read', () => {
        const int = setting({ minimum: -1, maximum: 10 });
        assert.deepStrictEqual([5, -1, 10].map((v) => valueProblem(int, v)), [undefined, undefined, undefined]);
        for (const bad of ['5x', 1.5, -2, 11, NaN, 1e300, null]) {
            assert.ok(valueProblem(int, bad), String(bad));
        }
        assert.ok(valueProblem(setting({ kind: 'boolean' }), 'true'));
        assert.ok(valueProblem(setting({ kind: 'enum', enum: ['a'] }), 'b'));
        assert.ok(valueProblem(setting({ kind: 'string' }), '  '));
        assert.ok(valueProblem(setting({ kind: 'list', pattern: '^[A-Z]+$' }), ['OK', 'not ok']));
        assert.ok(valueProblem(setting({ kind: 'list' }), []));
        assert.strictEqual(valueProblem(setting({ kind: 'credential' }), { secret: 'API_KEY' }), undefined);
        assert.strictEqual(valueProblem(setting({ kind: 'credential' }), '{{token}}'), undefined);
        assert.ok(valueProblem(setting({ kind: 'credential' }), { secret: 'has space' }));
        assert.ok(valueProblem(setting({ kind: 'credential' }), { secret: 'A', env: 'B' }));
        assert.ok(valueProblem(setting({ kind: 'object' }), {}));
    });

    it('knows where a profile keeps a setting', () => {
        const retry = setting({ path: ['run', 'retry'], profilePath: ['retry'] });
        assert.deepStrictEqual(pathIn(retry, layer({})), ['run', 'retry']);
        assert.deepStrictEqual(pathIn(retry, layer({ profile: 'a.b' })), ['profiles', 'a.b', 'retry']);
        assert.strictEqual(pathIn(setting({}), layer({ profile: 'dev' })), undefined);
    });
});

describe('settings page: edits', () => {
    const text = '{\n  // why\n  "http": {\n    "location": true, // gateway\n    "maxTime": 5\n  },\n  "profiles": { "dev": { "retry": 1 } }\n}\n';

    it('keep comments and the rest of the file', () => {
        assert.strictEqual(putSetting(text, ['http', 'maxTime'], 9), text.replace('5', '9'));
        const more = putSetting(text, ['run', 'retry'], 2);
        assert.ok(more.includes('// why') && more.includes('// gateway'));
        assert.strictEqual(readSettingsJson(more).run.retry, 2);
        assert.deepStrictEqual(readSettingsJson(putSetting('', ['run', 'retry'], 2)), { run: { retry: 2 } });
    });

    it('reset removes the sections it empties, but never a profile', () => {
        assert.deepStrictEqual(readSettingsJson(dropSetting('{"run":{"retry":1},"http":{}}', ['run', 'retry'])), { http: {} });
        assert.deepStrictEqual(readSettingsJson(dropSetting(text, ['profiles', 'dev', 'retry'])).profiles, { dev: {} });
        assert.deepStrictEqual(readSettingsJson(dropSetting('{"profiles":{"dev":{"mcp":{"hosts":["a"]}}}}', ['profiles', 'dev', 'mcp', 'hosts'])), { profiles: { dev: {} } });
        assert.strictEqual(dropSetting(text, ['run', 'retry']), text);
    });

    it('turn "auth": "none" into a method and back', () => {
        const off = '{"auth": "none"}';
        assert.deepStrictEqual(readSettingsJson(putSetting(off, ['auth', 'method'], 'basic')), { auth: { method: 'basic' } });
        assert.deepStrictEqual(readSettingsJson(putSetting(off, ['auth', 'certificate', 'cert'], 'c.pem')), { auth: { certificate: { cert: 'c.pem' } } });
        assert.deepStrictEqual(readSettingsJson(dropSetting(off, ['auth', 'method'])), {});
    });

    it('refuse a file with a syntax error', () => {
        assert.throws(() => putSetting('{"http": ', ['http', 'maxTime'], 1), /syntax error/);
    });
});
