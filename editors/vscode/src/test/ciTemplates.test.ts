import * as assert from 'assert';
import { githubWorkflow, gitlabJob, hasGitlabJob, installCommand, npmScript, workflowFile } from '../ciTemplates';

describe('CI templates', () => {
    it('runs the project from its folder with secrets from the CI secret store', () => {
        const yml = githubWorkflow('api-tests', 'api-tests', ['token']);
        assert.match(yml, /working-directory: api-tests/);
        assert.match(yml, /HURL_SECRET_token: \$\{\{ secrets\.TOKEN \}\}/);
        assert.match(yml, /run: hurl-tools run$/m);
        assert.doesNotMatch(githubWorkflow('p', '.', []), /env:/);
    });

    it('writes a GitLab job and an npm script', () => {
        assert.match(gitlabJob('api tests', 'api-tests', ['token']), /^api-tests:/);
        assert.match(gitlabJob('orders', 'orders', []), /^api-tests-orders:/);
        assert.strictEqual(npmScript('api-tests'), 'cd api-tests && hurl-tools run');
        assert.strictEqual(npmScript('.'), 'hurl-tools run');
    });

    it('quotes names and folders that YAML or a shell would misread', () => {
        const yml = githubWorkflow('shop: v2 #1', "it's my api", []);
        assert.match(yml, /^name: "API tests \(shop: v2 #1\)"$/m);
        assert.match(yml, /working-directory: "it's my api"$/m);
        assert.match(gitlabJob('p', 'my api', []), /^ {4}- "cd 'my api'"$/m);
        assert.match(gitlabJob('p', 'api', []), /^ {4}- cd api$/m);
        assert.strictEqual(npmScript('my api'), 'cd "my api" && hurl-tools run');
    });

    it('sees a GitLab job that is already there', () => {
        assert.ok(hasGitlabJob(`stages: []\n${gitlabJob('orders', 'orders', [])}`, 'orders'));
        assert.ok(!hasGitlabJob(gitlabJob('orders', 'orders', []), 'order'));
    });

    it('names the workflow file once, also for a project called api-tests', () => {
        assert.strictEqual(workflowFile('api-tests'), 'api-tests.yml');
        assert.strictEqual(workflowFile('api_tests'), 'api_tests.yml');
        assert.strictEqual(workflowFile('api-tests-orders'), 'api-tests-orders.yml');
        assert.strictEqual(workflowFile('orders'), 'api-tests-orders.yml');
        assert.strictEqual(workflowFile('my api'), 'api-tests-my-api.yml');
        assert.strictEqual(workflowFile('apitestsuite'), 'api-tests-apitestsuite.yml');
    });

    it('installs the hurl-tools release that matches the extension', () => {
        const yml = githubWorkflow('p', '.', [], '0.1.0');
        assert.match(yml, /raw\.githubusercontent\.com\/schroeder247\/hurl-tools\/v0\.1\.0\/scripts\/install\.sh \| HURL_TOOLS_VERSION=0\.1\.0 bash/);
        assert.match(yml, /name: Install hurl-tools 0\.1\.0$/m);
        assert.match(gitlabJob('p', '.', [], '0.1.0'), /HURL_TOOLS_VERSION=0\.1\.0 bash/);
        assert.match(installCommand(), /\/main\/scripts\/install\.sh \| bash$/);
    });
});
