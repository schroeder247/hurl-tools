import * as path from 'path';
import { runTests } from '@vscode/test-electron';

/** Launches VS Code with the extension and runs the integration suite. */
async function main(): Promise<void> {
    const extensionDevelopmentPath = path.resolve(__dirname, '../..');
    const extensionTestsPath = path.resolve(__dirname, './suite');
    const workspace = path.resolve(extensionDevelopmentPath, 'src/itest/fixture');
    await runTests({
        extensionDevelopmentPath,
        extensionTestsPath,
        launchArgs: [workspace, '--disable-extensions', '--disable-workspace-trust']
    });
}

main().catch((err) => {
    console.error(err);
    process.exit(1);
});
