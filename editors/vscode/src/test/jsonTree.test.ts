import * as assert from 'assert';
import { responseAssert, ResponseValueContext } from '../responseQuery';
import { jsonTree } from '../responseView';

/** The context VS Code hands a menu command: every enclosing element's, the innermost winning. */
function contextsAsMerged(html: string): Map<string, ResponseValueContext> {
    const out = new Map<string, ResponseValueContext>();
    const stack: object[] = [];
    for (const [tag, close] of html.matchAll(/<(\/?)\w+[^>]*>/g)) {
        if (close) {
            stack.pop();
            continue;
        }
        const raw = /data-vscode-context="([^"]*)"/.exec(tag)?.[1];
        const own = raw ? JSON.parse(raw.replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&')) : {};
        const merged = { ...stack.at(-1), ...own };
        stack.push(merged);
        if (raw) {
            out.set(own.jsonPath, merged);
        }
    }
    return out;
}

describe('jsonTree', () => {
    it('gives each value its own context, whatever object or array holds it', () => {
        const found = contextsAsMerged(jsonTree({ id: 7, user: { name: 'Ada' }, tags: ['a', null] }, '$'));
        const asserts = [...found].map(([p, c]) => [p, responseAssert(c)]);
        assert.deepStrictEqual(asserts, [
            ['$', 'jsonpath "$" exists'],
            ['$.id', 'jsonpath "$.id" == 7'],
            ['$.user', 'jsonpath "$.user" exists'],
            ['$.user.name', 'jsonpath "$.user.name" == "Ada"'],
            ['$.tags', 'jsonpath "$.tags" count == 2'],
            ['$.tags[0]', 'jsonpath "$.tags[0]" == "a"'],
            ['$.tags[1]', 'jsonpath "$.tags[1]" == null']
        ]);
    });
});
