import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { runTests } from '@vscode/test-electron';

/** Launches VS Code with the extension and runs the integration suite. */
async function main(): Promise<void> {
    const extensionDevelopmentPath = path.resolve(__dirname, '../..');
    const extensionTestsPath = path.resolve(__dirname, './suite');
    const workspace = path.resolve(extensionDevelopmentPath, 'src/itest/fixture');

    // A fresh profile whose settings point at the hurl-tools under test, so the extension
    // uses it from the moment it activates (the fixture folder activates it at startup).
    const userDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-itest-'));
    const settings: Record<string, unknown> = {
        'workbench.startupEditor': 'none',
        'chat.disableAIFeatures': true,
        'extensions.autoUpdate': false
    };
    if (process.env.HURL_TOOLS_PATH) {
        settings['hurl.server.path'] = process.env.HURL_TOOLS_PATH;
    }
    fs.mkdirSync(path.join(userDataDir, 'User'), { recursive: true });
    fs.writeFileSync(path.join(userDataDir, 'User', 'settings.json'), JSON.stringify(settings, null, 2));

    await runTests({
        extensionDevelopmentPath,
        extensionTestsPath,
        launchArgs: [workspace, '--disable-extensions', '--disable-workspace-trust', '--user-data-dir', userDataDir]
    });
}

main().catch((err) => {
    console.error(err);
    process.exit(1);
});
