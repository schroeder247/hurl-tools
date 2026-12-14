import * as path from 'path';
import Mocha from 'mocha';

export function run(): Promise<void> {
    const mocha = new Mocha({ ui: 'bdd', timeout: 60000, color: true });
    mocha.addFile(path.resolve(__dirname, 'extension.itest.js'));
    return new Promise((resolve, reject) => {
        mocha.run((failures) => (failures ? reject(new Error(`${failures} integration tests failed`)) : resolve()));
    });
}
