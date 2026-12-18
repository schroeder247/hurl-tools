import * as assert from 'assert';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { inheritedLevels, levelValueCount, newRequestTemplate } from '../project';

describe('workspace levels', () => {
    it('inherits from .hurl folders up to the repository, unless a project stands alone', () => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-levels-'));
        const mk = (...p: string[]) => fs.mkdirSync(path.join(root, ...p), { recursive: true });
        mk('.git');
        mk('.hurl');
        mk('apis', '.hurl');
        mk('apis', 'pets', '.hurl');
        mk('apis', 'alone', '.hurl');
        fs.writeFileSync(path.join(root, 'apis', 'alone', '.hurl', 'settings.json'), '{"inherit": false}');
        assert.deepStrictEqual(inheritedLevels(path.join(root, 'apis', 'pets')), [root, path.join(root, 'apis')]);
        assert.deepStrictEqual(inheritedLevels(path.join(root, 'apis', 'alone')), []);
        assert.deepStrictEqual(inheritedLevels(root), []);
        fs.rmSync(root, { recursive: true, force: true });
    });

    it('counts the values a level defines itself', () => {
        const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-count-'));
        fs.mkdirSync(path.join(dir, '.hurl'));
        fs.writeFileSync(path.join(dir, '.hurl', '.env'), 'host=x\nregion=eu\n');
        fs.writeFileSync(path.join(dir, '.hurl', 'settings.json'), '{"variables":{"inline":{"region":"us","tenant":"a"}}}');
        assert.strictEqual(levelValueCount(dir), 3);
        fs.rmSync(dir, { recursive: true, force: true });
    });

    it('starts a new request from the project base URL variable', () => {
        const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-newreq-'));
        fs.mkdirSync(path.join(dir, '.git'));
        fs.mkdirSync(path.join(dir, '.hurl'));
        assert.strictEqual(newRequestTemplate(dir), 'GET https://example.org\nHTTP 200\n');
        fs.writeFileSync(path.join(dir, '.hurl', '.env'), 'host=http://localhost:3000\n');
        assert.strictEqual(newRequestTemplate(dir), 'GET {{host}}\nHTTP 200\n');
        fs.rmSync(dir, { recursive: true, force: true });
    });
});
