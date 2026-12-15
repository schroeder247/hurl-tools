import * as assert from 'assert';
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
