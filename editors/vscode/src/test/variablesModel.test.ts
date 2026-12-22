import * as assert from 'assert';
import * as path from 'path';
import { removeDotenv, renameDotenv, setDotenv, typedValue } from '../projectEdit';
import { buildVariables, hasValue, nameProblem, placeAt, removeValue, renameValue, setValue, VariableSourceInfo } from '../variablesModel';
import { jsonBroken } from '../projectEdit';

const ws = path.resolve('/w/shop');
const root = path.join(ws, 'orders');
const file = (dir: string, name: string) => path.join(dir, '.hurl', name);
const src = (over: Partial<VariableSourceInfo>): VariableSourceInfo =>
    ({ source: '.env', kind: 'env', file: file(root, '.env'), line: 0, value: 'v', secret: false, dir: root, ...over });
const build = (variables: { name: string; sources: VariableSourceInfo[] }[], over: Partial<Parameters<typeof buildVariables>[0]> = {}) =>
    buildVariables({ info: { root, levels: [root, ws], variables }, projects: [root], profiles: ['dev', 'staging eu'], secrets: [], broken: [], read: () => '{"variables":{"secrets":{"inline":"x"}}}', ...over });

describe('variable editor: what it shows', () => {
    it('groups by the place the winning value comes from, in precedence order', () => {
        const { state } = build([
            { name: 'a', sources: [src({ kind: 'system', source: 'system env', file: null, dir: null })] },
            { name: 'b', sources: [src({ dir: ws, file: file(ws, '.env') })] },
            { name: 'c', sources: [src({}), src({ dir: ws, file: file(ws, '.env'), value: 'up' })] },
            { name: 'd', sources: [src({ kind: 'selected-profile', source: 'profile: staging eu', file: file(root, 'settings.json') })] },
            { name: 'e', sources: [src({ kind: 'cache', file: file(root, '.env.cache') })] },
            { name: 'f', sources: [src({ kind: 'env', dir: null, file: file(root, '.env.qa') })] }
        ]);
        assert.deepStrictEqual(state.groups.map((g) => [g.id, g.rows.map((r) => r.name)]),
            [['profile', ['d']], ['level0', ['c']], ['level1', ['b']], ['system', ['a']], ['cache', ['e']], ['unused', ['f']]]);
        const row = (id: string) => state.groups.find((g) => g.id === id)!.rows[0];
        assert.deepStrictEqual(['profile', 'level0', 'level1', 'system', 'cache', 'unused'].map((g) => row(g).editable), [true, true, true, false, false, true]);
        assert.strictEqual(row('level0').others[0].value, 'up');
        assert.strictEqual(row('level0').others[0].relation, 'overridden');
        assert.ok(row('system').canOverride && row('level1').canOverride && !row('level0').canOverride);
        assert.strictEqual(row('level0').whereFull, 'shop/orders/.hurl/.env');
    });

    it('keeps the stored value on top when a .hurl file also sets the variable', () => {
        const { state } = build([
            { name: 'host', sources: [src({ kind: 'option', source: '[Options]', file: path.join(root, 'a.hurl'), dir: null, value: 'x' }), src({ value: 'stored' })] },
            { name: 'id', sources: [src({ kind: 'capture', source: '[Captures]', file: path.join(root, 'a.hurl'), dir: null })] }
        ]);
        assert.strictEqual(state.groups[0].rows[0].value, 'stored');
        assert.deepStrictEqual(state.groups[0].rows[0].inFiles, ['shop/orders/a.hurl']);
        assert.strictEqual(state.groups[1].id, 'files');
        assert.ok(state.groups[1].readOnly);
    });

    it('never sends a secret to the page, wherever it is stored', () => {
        const { state, places } = build([
            { name: 'plain', sources: [src({ value: 'LEAK-1' })] },
            { name: 'inline', sources: [src({ kind: 'secret', source: 'secret', secret: true, value: 'LEAK-2', file: file(root, 'settings.json') })] },
            { name: 'missing', sources: [src({ kind: 'secret', source: 'secret', secret: true, file: file(root, 'settings.json') })] },
            { name: 'filed', sources: [src({ kind: 'secret', source: 'secret', secret: true, file: path.join(root, 'secrets.env') })] },
            { name: 'shell', sources: [src({ kind: 'system', source: 'system env', file: null, dir: null, value: '<secret>' })] }
        ], { secrets: [{ name: 'plain' }, { name: 'kept', owner: ws }, { name: 'missing' }] });
        assert.ok(!JSON.stringify(state).includes('LEAK'));
        const g = state.groups.find((x) => x.id === 'secrets')!;
        assert.deepStrictEqual(g.rows.map((r) => [r.name, r.set, r.editable, r.where]), [
            ['filed', true, true, 'secrets.env'], ['inline', true, true, 'settings.json'], ['kept', true, true, 'keychain'], ['missing', false, true, 'keychain'],
            ['plain', true, true, '.env'], ['shell', true, false, 'environment']]);
        // A secret of a level above is changed at that level.
        assert.deepStrictEqual(places.get(g.rows[2].id), { kind: 'keychain', root: ws });
        assert.strictEqual(places.get(g.rows[3].id)!.kind, 'keychain', 'a name that is only required never goes to settings.json');
        assert.strictEqual(places.get(g.rows[0].id)!.kind, 'env');
    });

    it('locks the values of a settings.json with a syntax error', () => {
        const f = file(root, 'settings.json');
        const { state } = build([{ name: 'a', sources: [src({ kind: 'settings', file: f })] }], { broken: [f] });
        assert.strictEqual(state.groups[0].rows[0].editable, false);
        assert.deepStrictEqual(state.broken, ['shop/orders/.hurl/settings.json']);
    });

    it('offers each level, the profiles and the keychain for a new variable', () => {
        const { state, targets } = build([]);
        assert.deepStrictEqual([...new Set(state.targets.map((t) => t.group))], ['This project', 'Only with a profile', 'Inherited level: shop', 'Secret']);
        const p = targets.get(state.targets.find((t) => t.label === 'staging eu')!.id)!;
        assert.deepStrictEqual((placeAt(p, 'x') as { path: string[] }).path, ['profiles', 'staging eu', 'variables', 'x']);
    });
});

describe('variable editor: writing', () => {
    const env = { kind: 'env' as const, file: '.env' };
    const json = (name: string) => ({ kind: 'json' as const, file: 'settings.json', path: ['variables', 'inline', name] });

    it('writes dotenv values that runs read back exactly', () => {
        assert.strictEqual(setDotenv('', 'q', 'say "hi" \\ back'), 'q="say "hi" \\ back"\n');
        assert.strictEqual(setDotenv('', 'zip', '007'), 'zip="007"\n');
        assert.strictEqual(setDotenv('n="42"\n', 'n', '43'), 'n="43"\n', 'text stays text');
        assert.strictEqual(setDotenv('a=1\n', 'a', '$& $1'), 'a="$& $1"\n');
        assert.throws(() => setValue('', env, 'pem', 'a\nb'), /several lines/);
    });

    it('keeps export, spacing, CRLF and a byte order mark', () => {
        assert.strictEqual(setDotenv('\uFEFFexport a = 1\r\n# c\r\nb=2\r\n', 'a', '5'), '\uFEFFexport a = 5\r\n# c\r\nb=2\r\n');
        assert.strictEqual(renameDotenv('export port=1\n', 'port', 'p'), 'export p=1\n');
    });

    it('changes the line runs use when a name is set twice, and deletes both', () => {
        assert.strictEqual(setDotenv('a=1\nb=2\na=3\n', 'a', '9'), 'a=1\nb=2\na=9\n');
        assert.strictEqual(removeDotenv('a=1\nb=2\na=3\n', 'a'), 'b=2\n');
        assert.strictEqual(removeDotenv('#a=1\nab=2\n', 'a'), '#a=1\nab=2\n');
    });

    it('types settings values without changing what was typed', () => {
        for (const text of ['007', '1.10', '12345678901234567890', '1e5', '-0']) {
            assert.strictEqual(typedValue(text), text);
        }
        assert.strictEqual(typedValue('-1.5'), -1.5);
        assert.match(setValue('{"variables":{"inline":{"n":"42"}}}', json('n'), 'n', '43'), /"n":"43"/);
        assert.match(setValue('{"variables":{"inline":{"n":42}}}', json('n'), 'n', '43'), /"n":43/);
        assert.match(setValue('{}', json('n'), 'n', 'null'), /"n": ?"null"/, 'null would drop it from the list');
    });

    it('keeps comments, and refuses a file with a syntax error', () => {
        const text = '\uFEFF{\n  // shared\n  "variables": { "inline": { "a": "1", /* why */ "b": "x", } }\n}\n';
        const renamed = renameValue(text, json('b'), 'b', 'c');
        assert.strictEqual(renamed, text.replace('"b"', '"c"'));
        assert.throws(() => renameValue(text, json('b'), 'b', 'a'), /already set/);
        assert.match(removeValue(text, json('b'), 'b'), /\/\/ shared/);
        assert.ok(!jsonBroken(text) && !jsonBroken('') && jsonBroken('{"a": '));
        assert.throws(() => setValue('{"variables": {', json('a'), 'a', '1'), /syntax error/);
    });

    it('knows what is set and which names work', () => {
        assert.ok(hasValue('a=\n', env, 'a') && !hasValue('#a=1\n', env, 'a'));
        assert.ok(hasValue('{"variables":{"inline":{"a":null}}}', json('a'), 'a'));
        assert.ok(!nameProblem('api-key') && nameProblem('1a') && nameProblem('a b') && nameProblem('newUuid'));
    });
});
