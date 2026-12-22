import * as assert from 'assert';
import { numberText, parseJson } from '../json';

describe('parseJson', () => {
    it('keeps numbers that JavaScript would change', () => {
        const text = '{"id":12345678901234567890,"d":0.12345678901234567891,"e":1e400,"n":[-9007199254740993]}';
        assert.strictEqual(JSON.stringify(parseJson(text)), text);
        assert.strictEqual(numberText((parseJson(text) as { id: unknown }).id), '12345678901234567890');
    });

    it('reads every other value as JSON.parse does', () => {
        const text = '{"a":1.5,"b":9007199254740991,"c":1e21,"s":"12345678901234567890","z":0.10000000000000000000,"t":[true,null,-0.25]}';
        assert.deepStrictEqual(parseJson(text), JSON.parse(text));
        assert.strictEqual(numberText('7'), undefined);
        assert.strictEqual(numberText({ rawJSON: '7' }), undefined);
        assert.throws(() => parseJson('{"a": 12345678901234567890'), SyntaxError);
    });
});
