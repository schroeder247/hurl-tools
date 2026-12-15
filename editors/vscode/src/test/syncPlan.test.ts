import * as assert from 'assert';
import {
    errorSource, findings, hasWrites, isLocal, looksLikeSpec, nameFrom, parsePlan, pendingBySource, readSources,
    serverFor, sourceSpan, summary, SyncPlan, withSource, writes
} from '../syncPlan';

const plan: SyncPlan = {
    version: 1,
    root: '/p',
    errors: ['remote: Could not download https://x/openapi.json'],
    changes: [
        { path: '.hurl/generated/pets/pets/listPets.hurl', action: 'unchanged', source: 'pets', operation: 'listPets' },
        { path: '.hurl/generated/pets/pets/addPet.hurl', action: 'create', source: 'pets', operation: 'addPet', content: 'POST {{host}}/pets\n' },
        { path: '.hurl/generated/pets/pets/getPet.hurl', action: 'update', source: 'pets', operation: 'getPet', content: 'GET x\n' },
        { path: '.hurl/generated/pets/pets/edit.hurl', action: 'conflict', source: 'pets', operation: 'editPet', content: 'PUT x\n' },
        { path: '.hurl/generated/pets/pets/old.hurl', action: 'removed', source: 'pets', operation: 'oldPet' },
        { path: '.hurl/schemas/operations.json', action: 'write', content: '{}' },
        { path: '.hurl/sync.lock', action: 'write', content: '{}' },
        { path: '.hurl/schemas/generated/pets.gone.request.schema.json', action: 'delete' }
    ]
};

describe('sync plan', () => {
    it('parses the CLI output, or reports its first line', () => {
        assert.strictEqual(parsePlan(JSON.stringify(plan)).changes.length, 8);
        assert.throws(() => parsePlan('error: No API descriptions to sync\nmore'), /No API descriptions/);
    });

    it('lists writes as create, update, write, delete', () => {
        assert.deepStrictEqual(writes(plan).map((c) => c.action), ['create', 'update', 'write', 'write', 'delete']);
        assert.ok(hasWrites(plan));
        assert.ok(!hasWrites({ ...plan, changes: [{ path: '.hurl/sync.lock', action: 'write', content: '' }] }));
    });

    it('summarizes requests only', () => {
        assert.strictEqual(summary(plan), '1 new, 1 updated, 1 to review, 1 removed upstream');
        assert.strictEqual(summary({ ...plan, errors: [], changes: [] }), 'up to date');
    });

    it('reports conflicts and removed operations with the upstream version', () => {
        const f = findings(plan);
        assert.deepStrictEqual(f.map((x) => [x.kind, x.operation]), [['conflict', 'editPet'], ['removed', 'oldPet']]);
        assert.strictEqual(f[0].upstream, 'PUT x\n');
        assert.deepStrictEqual([...pendingBySource(plan)], [['pets', { create: 1, update: 1 }]]);
        assert.strictEqual(errorSource(plan.errors[0]), 'remote');
    });

    it('reads, locates and adds sources in JSONC settings', () => {
        const text = '{\n  // shared\n  "variables": {},\n  "sync": { "sources": [ { "name": "pets", "from": "pets.yaml" } ] }\n}\n';
        assert.deepStrictEqual(readSources(text), [{ name: 'pets', from: 'pets.yaml', command: undefined, output: undefined, hostVariable: undefined }]);
        assert.strictEqual(text.slice(sourceSpan(text, 'pets')!.offset).startsWith('"pets"'), true);
        const added = withSource(text, { name: 'todo', from: 'https://x/todo.json' });
        assert.ok(added.includes('// shared'), 'comments are kept');
        assert.deepStrictEqual(readSources(added).map((s) => s.name), ['pets', 'todo']);
        const replaced = withSource(added, { name: 'pets', from: 'pets-v2.yaml' });
        assert.deepStrictEqual(readSources(replaced).map((s) => [s.name, s.from]), [['pets', 'pets-v2.yaml'], ['todo', 'https://x/todo.json']]);
        assert.deepStrictEqual(readSources(withSource('', { name: 'a', from: 'a.json' })).map((s) => s.name), ['a']);
        assert.deepStrictEqual(readSources(withSource('{ "http": {} }', { name: 'a', from: 'a.json' })).map((s) => s.name), ['a']);
    });

    it('names sources like the CLI', () => {
        assert.strictEqual(nameFrom('specs/petstore.yaml'), 'petstore');
        assert.strictEqual(nameFrom('https://x/api/v3/openapi.json'), 'x');
        assert.strictEqual(nameFrom('store-swagger-2.0.json'), 'store-swagger-2-0');
        assert.strictEqual(nameFrom('https://x/v2/swagger.json?x=1'), 'x');
        assert.strictEqual(nameFrom('https://petstore3.swagger.io/api/v3/openapi.json'), 'petstore3');
        assert.strictEqual(nameFrom('https://raw.githubusercontent.com/stripe/openapi/master/openapi/spec3.json'), 'stripe');
        assert.strictEqual(nameFrom('https://api.github.com/openapi.yaml'), 'github');
        assert.strictEqual(nameFrom('openapi.json'), 'api');
    });

    it('tells local files from URLs and commands, and spots descriptions', () => {
        assert.ok(isLocal({ name: 'a', from: 'a.json' }));
        assert.ok(!isLocal({ name: 'a', from: 'https://x/a.json' }));
        assert.ok(!isLocal({ name: 'a', command: 'make spec' }));
        assert.ok(looksLikeSpec('{\n  "openapi": "3.1.0",'));
        assert.ok(looksLikeSpec('swagger: "2.0"\ninfo:'));
        assert.ok(!looksLikeSpec('{ "name": "my-app", "version": "3.0.0" }'));
    });

    it('finds the server for the host variable', () => {
        const ops = JSON.stringify({ sources: [{ name: 'pets', server: 'https://pets.example.com/v1', hostVariable: 'petsHost' }] });
        assert.deepStrictEqual(serverFor(ops, 'pets'), { server: 'https://pets.example.com/v1', variable: 'petsHost' });
        assert.strictEqual(serverFor(ops, 'other'), undefined);
    });
});
