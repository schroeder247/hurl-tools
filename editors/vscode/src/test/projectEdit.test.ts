import * as assert from 'assert';
import { applyEdits, modify } from 'jsonc-parser';
import {
    addProfile, attachHook, dotenvValue, jsonEditOptions, removeDotenv, removeProfile, removeSettingsVariable, renameDotenv,
    renameProfile, renameSettingsVariable, requireSecret, setDotenv, setSettingsVariable, settingsVariables, typedValue
} from '../projectEdit';

describe('project edits', () => {
    it('sets, renames and removes dotenv variables in place', () => {
        const text = '# API\nhost=http://a\nuser=bob\n';
        assert.strictEqual(setDotenv(text, 'user', 'alice'), '# API\nhost=http://a\nuser=alice\n');
        assert.strictEqual(setDotenv(text, 'token', 'a b'), '# API\nhost=http://a\nuser=bob\ntoken="a b"\n');
        assert.strictEqual(setDotenv('', 'x', '1'), 'x=1\n');
        assert.strictEqual(renameDotenv(text, 'user', 'login'), '# API\nhost=http://a\nlogin=bob\n');
        assert.strictEqual(removeDotenv(text, 'host'), '# API\nuser=bob\n');
        assert.strictEqual(dotenvValue('has#hash'), '"has#hash"');
    });

    it('edits settings.json variables and keeps comments', () => {
        const text = '{\n    // shared\n    "variables": { "inline": { "host": "a" } }\n}\n';
        const set = setSettingsVariable(text, {}, 'port', 8080);
        assert.match(set, /\/\/ shared/);
        assert.deepStrictEqual(settingsVariables(set, {}), { host: 'a', port: 8080 });
        assert.deepStrictEqual(settingsVariables(removeSettingsVariable(set, {}, 'host'), {}), { port: 8080 });
        assert.deepStrictEqual(settingsVariables(renameSettingsVariable(set, {}, 'host', 'base'), {}), { port: 8080, base: 'a' });
        const dev = setSettingsVariable('', { profile: 'dev' }, 'host', 'http://localhost');
        assert.deepStrictEqual(settingsVariables(dev, { profile: 'dev' }), { host: 'http://localhost' });
    });

    it('adds, renames and removes profiles', () => {
        const text = addProfile('{}', 'dev');
        assert.deepStrictEqual(JSON.parse(text).profiles, { dev: { variables: {} } });
        const renamed = renameProfile(setSettingsVariable(text, { profile: 'dev' }, 'a', 1), 'dev', 'local');
        assert.deepStrictEqual(JSON.parse(renamed).profiles, { local: { variables: { a: 1 } } });
        assert.deepStrictEqual(JSON.parse(removeProfile(renamed, 'local')).profiles, {});
    });

    it('records required secrets once', () => {
        const once = requireSecret('{}', 'token');
        assert.deepStrictEqual(JSON.parse(requireSecret(once, 'token')).variables.requiredSecrets, ['token']);
    });

    it('types numbers and booleans typed into an input box', () => {
        assert.strictEqual(typedValue('42'), 42);
        assert.strictEqual(typedValue('true'), true);
        assert.strictEqual(typedValue('http://x'), 'http://x');
    });

    it('attaches a hook above a request once', () => {
        const text = '# Login\nPOST {{host}}/login\nHTTP 200\n';
        const once = attachHook(text, 1, 'before', 'sign.js');
        assert.strictEqual(once, '# Login\n# @before sign.js\nPOST {{host}}/login\nHTTP 200\n');
        assert.strictEqual(attachHook(once, 2, 'before', 'sign.js'), once);
    });
});

describe('attachHook line endings', () => {
    it('keeps CRLF files CRLF', () => {
        assert.strictEqual(attachHook('GET x\r\nHTTP 200\r\n', 0, 'after', 'a.js'), '# @after a.js\r\nGET x\r\nHTTP 200\r\n');
    });
});

describe('jsonEditOptions', () => {
    const add = (text: string, path: string[], value: unknown) => applyEdits(text, modify(text, path, value, jsonEditOptions(text)));

    it('keeps a file\'s own indentation when adding a key', () => {
        const two = '{\n  "profiles": {\n    "dev": {\n      "insecure": true\n    }\n  }\n}\n';
        assert.strictEqual(
            add(two, ['files', 'patterns'], ['**/*.hurl']),
            '{\n  "profiles": {\n    "dev": {\n      "insecure": true\n    }\n  },\n  "files": {\n    "patterns": [\n      "**/*.hurl"\n    ]\n  }\n}\n'
        );
        const tabs = '{\n\t"a": 1\n}\n';
        assert.strictEqual(add(tabs, ['b'], 2), '{\n\t"a": 1,\n\t"b": 2\n}\n');
    });

    it('leaves a one-line file on one line, so the diff is the new key only', () => {
        const pkg = '{ "name": "shop", "scripts": { "start": "node server.js" } }\n';
        const out = add(pkg, ['scripts', 'test:api'], 'cd api-tests && hurl-tools run');
        assert.strictEqual(out.trim().split('\n').length, 1);
        assert.deepStrictEqual(JSON.parse(out).scripts, { start: 'node server.js', 'test:api': 'cd api-tests && hurl-tools run' });
    });

    it('writes two spaces into an empty file', () => {
        assert.strictEqual(add('{}\n', ['a'], 1), '{\n  "a": 1\n}\n');
    });
});

describe('edits that could lose something', () => {
    it('quotes text that Hurl would read as another number', () => {
        for (const v of ['1234e56', '1e+21', 'inf', 'NaN', '+1', '.5', '5.', '-0', '007']) {
            assert.strictEqual(dotenvValue(v), `"${v}"`);
            assert.strictEqual(typedValue(v), v);
        }
        assert.deepStrictEqual(['12', '-3', '1.5', 'e5', 'information'].map(dotenvValue), ['12', '-3', '1.5', 'e5', 'information']);
    });

    it('refuses to edit JSON with a syntax error', () => {
        assert.throws(() => setSettingsVariable('{ "variables": { "a": 1 ', {}, 'b', 1), /settings\.json has a syntax error/);
    });

    it('renames in place, with comments', () => {
        const text = '{\n  "profiles": {\n    // local\n    "dev": { "insecure": true },\n    "prod": {}\n  }\n}\n';
        assert.strictEqual(renameProfile(text, 'dev', 'local'), text.replace('"dev"', '"local"'));
    });
});
