import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { runTests } from '@vscode/test-electron';

/** One VS Code launch: a workspace, the suite that runs in it, and how it is opened. */
interface Scenario {
    name: string;
    /** A folder or a .code-workspace file, relative to src/itest. */
    workspace: string;
    /** Compiled suite file in out-test/itest. The extension under test is the esbuild bundle in out/, as shipped. */
    suite: string;
    /** False opens the workspace in Restricted Mode. */
    trusted: boolean;
    /** Opens a fresh copy of the workspace, for suites that change its files. */
    copy?: boolean;
    /** Talks to public APIs on the internet: runs only with HURL_ITEST_NETWORK=1. */
    network?: boolean;
    /** Environment variables for this launch. */
    env?: Record<string, string>;
    /** User settings over the defaults below. */
    settings?: Record<string, unknown>;
}

const SCENARIOS: Scenario[] = [
    { name: 'single folder', workspace: 'fixture', suite: 'extension.itest.js', trusted: true },
    { name: 'multi-root: embedded and standalone projects', workspace: 'multiroot/multi.code-workspace', suite: 'multiroot.itest.js', trusted: true },
    { name: 'a project without Hurl', workspace: 'plain', suite: 'plain.itest.js', trusted: true },
    { name: 'every command', workspace: 'commands', suite: 'commands.itest.js', trusted: true, copy: true },
    { name: 'authoring with IntelliSense', workspace: 'authoring', suite: 'authoring.itest.js', trusted: true, copy: true },
    { name: 'automating with scripts', workspace: 'scripts', suite: 'scripts.itest.js', trusted: true, copy: true },
    { name: 'realistic workflows', workspace: 'regression', suite: 'regression.itest.js', trusted: true, copy: true },
    { name: 'scripting against public APIs', workspace: '../../../../examples/public-apis', suite: 'publicApis.itest.js', trusted: true, copy: true, network: true },
    { name: 'syntax colors', workspace: 'colors', suite: 'colors.itest.js', trusted: true },
    { name: 'start page and sidebar', workspace: 'regression', suite: 'sidebar.itest.js', trusted: true, copy: true },
    { name: 'debugging', workspace: 'debugging', suite: 'debugging.itest.js', trusted: true, copy: true },
    { name: 'variable editor', workspace: 'variables', suite: 'variables.itest.js', trusted: true, copy: true, env: { HURL_VARIABLE_build_id: 'local-1', HURL_SECRET_shell_token: 'LEAK-shell' } },
    { name: 'settings page', workspace: 'variables', suite: 'settings.itest.js', trusted: true, copy: true },
    { name: 'hostile input', workspace: 'hostile', suite: 'hostile.itest.js', trusted: true, copy: true },
    // VS Code's agents only see MCP servers with its AI features on.
    { name: 'AI agents (MCP)', workspace: 'agents', suite: 'agents.itest.js', trusted: true, copy: true, settings: { 'chat.disableAIFeatures': false } }
    // Restricted Mode cannot be tested here: VS Code trusts every workspace while it
    // runs extension tests.
];

/** Launches VS Code once per scenario with the extension and runs that scenario's suite. */
async function main(): Promise<void> {
    const extensionDevelopmentPath = path.resolve(__dirname, '../..');
    const extensionTestsPath = path.resolve(__dirname, './suite');
    const only = process.env.HURL_ITEST_SCENARIO;
    const failed: string[] = [];

    for (const scenario of SCENARIOS) {
        if (only && !scenario.suite.startsWith(only)) {
            continue;
        }
        if (scenario.network && process.env.HURL_ITEST_NETWORK !== '1') {
            console.log(`\n=== Skipped (needs HURL_ITEST_NETWORK=1): ${scenario.name} ===`);
            continue;
        }
        console.log(`\n=== Scenario: ${scenario.name} ===`);
        let workspace = path.resolve(extensionDevelopmentPath, 'src/itest', scenario.workspace);
        if (scenario.copy) {
            const copy = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-ws-')), path.basename(workspace));
            fs.cpSync(workspace, copy, { recursive: true });
            workspace = copy;
        }

        // A fresh profile whose settings point at the hurl-tools under test, so the
        // extension uses it from the moment it activates.
        const userDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-itest-'));
        const settings: Record<string, unknown> = {
            'workbench.startupEditor': 'none',
            'chat.disableAIFeatures': true,
            'extensions.autoUpdate': false
        };
        if (!scenario.trusted) {
            settings['security.workspace.trust.enabled'] = true;
            settings['security.workspace.trust.startupPrompt'] = 'never';
            settings['security.workspace.trust.banner'] = 'never';
            settings['security.workspace.trust.untrustedFiles'] = 'open';
        }
        if (process.env.HURL_TOOLS_PATH) {
            settings['hurl.server.path'] = process.env.HURL_TOOLS_PATH;
        }
        Object.assign(settings, scenario.settings);
        fs.mkdirSync(path.join(userDataDir, 'User'), { recursive: true });
        fs.writeFileSync(path.join(userDataDir, 'User', 'settings.json'), JSON.stringify(settings, null, 2));

        const launchArgs = [workspace, '--disable-extensions', '--user-data-dir', userDataDir];
        if (scenario.trusted) {
            launchArgs.push('--disable-workspace-trust');
        }
        try {
            await runTests({
                extensionDevelopmentPath,
                extensionTestsPath,
                extensionTestsEnv: { HURL_ITEST_SUITE: scenario.suite, HURL_ITEST_GREP: process.env.HURL_ITEST_GREP, ...scenario.env },
                // A VS Code already on disk (for machines that cannot download one).
                vscodeExecutablePath: process.env.HURL_ITEST_VSCODE || undefined,
                launchArgs
            });
        } catch (err) {
            console.error(`Scenario failed: ${scenario.name}`, err);
            failed.push(scenario.name);
        }
    }
    if (failed.length) {
        throw new Error(`Failed scenarios: ${failed.join(', ')}`);
    }
}

// Exit explicitly: when a VS Code download is aborted and retried, @vscode/test-electron
// can leave the abandoned extraction (a tar child) running, which kept this process alive
// after every scenario had passed until CI timed the step out.
main().then(
    () => process.exit(0),
    (err) => {
        console.error(err);
        process.exit(1);
    }
);
