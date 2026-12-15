import * as assert from 'assert';
import { githubWorkflow, gitlabJob, npmScript } from '../ciTemplates';

describe('CI templates', () => {
    it('runs the project from its folder with secrets from the CI secret store', () => {
        const yml = githubWorkflow('api-tests', 'api-tests', ['token']);
        assert.match(yml, /working-directory: api-tests/);
        assert.match(yml, /HURL_SECRET_token: \$\{\{ secrets\.TOKEN \}\}/);
        assert.match(yml, /run: hurl-tools run$/m);
        assert.doesNotMatch(githubWorkflow('p', '.', []), /env:/);
    });

    it('writes a GitLab job and an npm script', () => {
        assert.match(gitlabJob('api tests', 'api-tests', ['token']), /^api-tests-api-tests:/);
        assert.strictEqual(npmScript('api-tests'), 'cd api-tests && hurl-tools run');
        assert.strictEqual(npmScript('.'), 'hurl-tools run');
    });
});
