import * as assert from 'assert';
import * as fs from 'fs';
import * as path from 'path';
import { opensVariable } from '../typing';

describe('opensVariable', () => {
    it('opens the list once `{{` is typed, auto-closed or not', () => {
        assert.ok(opensVariable('GET {{', '{'));
        assert.ok(opensVariable('GET {{', '{}'));
        assert.ok(opensVariable('GET {{', '{{}}'));
        assert.ok(opensVariable('{{', '{'));
    });
    it('stays shut for a single brace, a third brace or other text', () => {
        assert.ok(!opensVariable('GET {', '{'));
        assert.ok(!opensVariable('GET {{{', '{'));
        assert.ok(!opensVariable('GET {{', 'x'));
        assert.ok(!opensVariable('GET {{', ''));
    });
});

describe('auto-closing pairs', () => {
    it('close with one character, since typing steps over only the first of a longer close', () => {
        const file = path.join(__dirname, '../../language-configuration.json');
        const { autoClosingPairs } = JSON.parse(fs.readFileSync(file, 'utf8')) as { autoClosingPairs: { close: string }[] };
        assert.deepStrictEqual(autoClosingPairs.filter((p) => p.close.length > 1), []);
        assert.ok(autoClosingPairs.some((p) => p.close === '}'), '`{{` closes as two pairs');
    });
});
