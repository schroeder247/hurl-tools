import * as path from 'path';
import Mocha from 'mocha';

export function run(): Promise<void> {
    const suite = process.env.HURL_ITEST_SUITE ?? 'extension.itest.js';
    console.log(`Hurl integration suite starting: ${suite}`);
    const mocha = new Mocha({ ui: 'bdd', timeout: 60000, color: false });
    // HURL_ITEST_GREP runs only the tests whose names match, while working on one.
    if (process.env.HURL_ITEST_GREP) {
        mocha.grep(process.env.HURL_ITEST_GREP);
    }
    mocha.addFile(path.resolve(__dirname, suite));
    return new Promise((resolve, reject) => {
        mocha.run((failures) => (failures ? reject(new Error(`${failures} integration tests failed`)) : resolve()));
    });
}
