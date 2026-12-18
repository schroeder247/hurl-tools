import * as assert from 'assert';
import { githubWorkflow, gitlabJob, installCommand, npmScript } from '../ciTemplates';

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

    it('installs the hurl-tools release that matches the extension', () => {
        const yml = githubWorkflow('p', '.', [], '0.1.0');
        assert.match(yml, /raw\.githubusercontent\.com\/schroeder247\/hurl-tools\/v0\.1\.0\/scripts\/install\.sh \| HURL_TOOLS_VERSION=0\.1\.0 bash/);
        assert.match(yml, /name: Install hurl-tools 0\.1\.0$/m);
        assert.match(gitlabJob('p', '.', [], '0.1.0'), /HURL_TOOLS_VERSION=0\.1\.0 bash/);
        assert.match(installCommand(), /\/main\/scripts\/install\.sh \| bash$/);
    });
});
