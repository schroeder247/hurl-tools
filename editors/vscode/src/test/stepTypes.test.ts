import * as assert from 'assert';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import * as ts from 'typescript';
import { collectSteps, JSCONFIG, jsonType, projectTypes, untypedHooks } from '../project';

describe('typed steps for hooks', () => {
    it('finds hook exports without Hurl types', () => {
        const src = [
            'export function before({ steps }) {}',
            '/** @param {HurlAfterContext} ctx */',
            'export async function after({ response }) {}',
            '/**',
            ' * Docs only.',
            ' */',
            '  export async function after(ctx) {}',
            'function before() {}'
        ].join('\n');
        assert.deepStrictEqual(untypedHooks(src), [
            { line: 0, phase: 'before', indent: '' },
            { line: 6, phase: 'after', indent: '  ' }
        ]);
    });

    it('infers JSON body types', () => {
        assert.strictEqual(jsonType({ id: 7, tags: ['a'], 'x-y': null, nested: { ok: true } }),
            '{ id: number; tags: string[]; "x-y": null; nested: { ok: boolean } }');
        assert.strictEqual(jsonType([]), 'unknown[]');
        assert.strictEqual(jsonType([1, 'a']), '(number | string)[]');
    });

    it('lets hooks use cached step data with completion and type errors', () => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-steps-'));
        const hurl = path.join(root, '.hurl');
        fs.mkdirSync(path.join(hurl, 'cache', 'api'), { recursive: true });
        fs.mkdirSync(path.join(hurl, 'scripts'), { recursive: true });
        fs.mkdirSync(path.join(hurl, 'types'), { recursive: true });
        fs.writeFileSync(path.join(hurl, 'cache', 'api', 'auth.hurl.json'), JSON.stringify({
            version: 3,
            entries: [
                { index: 1, name: 'login', response: { body: { token: 'abc', user: { id: 7 } } } },
                { index: 2, response: { body: { ignored: true } } }
            ]
        }));
        fs.writeFileSync(path.join(hurl, 'jsconfig.json'), JSCONFIG);
        fs.copyFileSync(path.join(__dirname, '..', '..', 'types', 'hurl.d.ts'), path.join(hurl, 'types', 'hurl.d.ts'));

        const steps = collectSteps(root);
        assert.deepStrictEqual(steps.map((s) => s.name), ['login']);
        fs.writeFileSync(path.join(hurl, 'types', 'project.d.ts'), projectTypes({ host: 'x' }, [], steps));

        const script = path.join(hurl, 'scripts', 'use.js');
        fs.writeFileSync(script, [
            '/** @param {HurlBeforeContext} ctx */',
            'export function before({ steps, vars }) {',
            '    /** @type {string} */',
            '    const token = steps.login.response.json().token;',
            '    /** @type {number} */',
            '    const id = steps.login.response.json().user.id;',
            '    /** @type {string} */',
            '    const wrong = steps.login.response.json().user.id;',
            '    const any = steps[2]?.response?.json().whatever;',
            '    vars.set("token", token + id + any + wrong);',
            '}',
            ''
        ].join('\n'));

        const config = ts.parseJsonConfigFileContent(JSON.parse(JSCONFIG), ts.sys, hurl);
        const program = ts.createProgram(config.fileNames, config.options);
        const diags = ts.getPreEmitDiagnostics(program).filter((d) => d.file?.fileName === script.replace(/\\/g, '/'));
        const messages = diags.map((d) => `${d.file!.getLineAndCharacterOfPosition(d.start!).line + 1}: ${ts.flattenDiagnosticMessageText(d.messageText, ' ')}`);
        assert.strictEqual(messages.length, 1, messages.join('\n'));
        assert.match(messages[0], /^8: Type 'number' is not assignable to type 'string'/);

        // Completion inside steps.login.response.json(). offers the cached fields.
        const files = new Map(config.fileNames.map((f) => [f, fs.readFileSync(f, 'utf8')]));
        const host: ts.LanguageServiceHost = {
            getCompilationSettings: () => config.options,
            getScriptFileNames: () => [...files.keys()],
            getScriptVersion: () => '1',
            getScriptSnapshot: (f) => (files.has(f) || fs.existsSync(f) ? ts.ScriptSnapshot.fromString(files.get(f) ?? fs.readFileSync(f, 'utf8')) : undefined),
            getCurrentDirectory: () => hurl,
            getDefaultLibFileName: (o) => ts.getDefaultLibFilePath(o),
            fileExists: ts.sys.fileExists,
            readFile: ts.sys.readFile
        };
        const service = ts.createLanguageService(host);
        const text = files.get(script.replace(/\\/g, '/'))!;
        const at = text.indexOf('json().token') + 'json().'.length;
        const names = service.getCompletionsAtPosition(script.replace(/\\/g, '/'), at, {})?.entries.map((e) => e.name) ?? [];
        assert.ok(names.includes('token') && names.includes('user'), names.join(','));
        const stepAt = text.indexOf('steps.login') + 'steps.'.length;
        const stepNames = service.getCompletionsAtPosition(script.replace(/\\/g, '/'), stepAt, {})?.entries.map((e) => e.name) ?? [];
        assert.ok(stepNames.includes('login'), stepNames.join(','));
        fs.rmSync(root, { recursive: true, force: true });
    });
});
