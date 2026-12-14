import * as assert from 'assert';
import {
    addProfile, attachHook, dotenvValue, removeDotenv, removeProfile, removeSettingsVariable, renameDotenv,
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
