import * as assert from 'assert';
import * as path from 'path';
import { isValidSecretName, missingSecrets, parseSettings, projectLocation, secretEnv } from '../project';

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
