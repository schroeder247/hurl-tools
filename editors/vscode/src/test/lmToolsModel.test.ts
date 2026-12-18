import * as assert from 'assert';
import { findRequestLine, requestAt } from '../lmToolsModel';

const FILE = ['# @name login', '# @before sign.js', 'POST {{host}}/login', 'HTTP 200', '', '# @name me', 'GET {{host}}/me', 'HTTP 200', ''].join('\n');

describe('editor tools for agents', () => {
    it('finds the request at the cursor, with its comments and name', () => {
        const r = requestAt(FILE, 3);
        assert.deepStrictEqual(r, { line: 3, method: 'POST', url: '{{host}}/login', name: 'login', text: '# @name login\n# @before sign.js\nPOST {{host}}/login\nHTTP 200' });
        // On the comment block above a request: that request.
        assert.strictEqual(requestAt(FILE, 5)?.name, 'me');
    });
    it('resolves a name or a line to the request line', () => {
        assert.strictEqual(findRequestLine(FILE, { name: 'me' }), 7);
        assert.strictEqual(findRequestLine(FILE, { line: 4 }), 3);
        assert.strictEqual(findRequestLine(FILE, { name: 'nope' }), undefined);
        assert.strictEqual(findRequestLine(FILE, {}), 3);
    });
});
