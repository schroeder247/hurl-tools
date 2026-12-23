import * as assert from 'assert';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import * as ts from 'typescript';
import { collectSteps, JSCONFIG, jsonType, projectTypes, untypedHooks } from '../project';

describe('typed steps for hooks', function () {
    // These run the TypeScript compiler, which takes seconds on a busy machine.
    this.timeout(30_000);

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
            '    /** @type {string} */',
            '    const other = steps.from("api/auth.hurl").login?.response?.json().token ?? "";',
            '    /** @type {string} */',
            '    const bad = steps.from("api/auth.hurl").login?.response?.json().user.id ?? "";',
            '    const loose = steps.from("new.hurl")[1]?.captures.x;',
            '    vars.set("token", token + id + any + wrong + other + bad + loose);',
            '}',
            ''
        ].join('\n'));

        const config = ts.parseJsonConfigFileContent(JSON.parse(JSCONFIG), ts.sys, hurl);
        const program = ts.createProgram(config.fileNames, config.options);
        const diags = ts.getPreEmitDiagnostics(program).filter((d) => d.file?.fileName === script.replace(/\\/g, '/'));
        const messages = diags.map((d) => `${d.file!.getLineAndCharacterOfPosition(d.start!).line + 1}: ${ts.flattenDiagnosticMessageText(d.messageText, ' ')}`);
        assert.strictEqual(messages.length, 2, messages.join('\n'));
        assert.match(messages[0], /^8: Type 'number' is not assignable to type 'string'/);

        assert.match(messages[1], /^13: Type 'number \| ""' is not assignable to type 'string'/);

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
        const fileAt = text.indexOf('from("') + 'from("'.length;
        const fileNames = service.getCompletionsAtPosition(script.replace(/\\/g, '/'), fileAt, {})?.entries.map((e) => e.name) ?? [];
        assert.ok(fileNames.includes('api/auth.hurl'), fileNames.join(','));
        fs.rmSync(root, { recursive: true, force: true });
    });

    it('types plain scripts with no export or JSDoc, each in its own scope', () => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-plain-'));
        const hurl = path.join(root, '.hurl');
        fs.mkdirSync(path.join(hurl, 'scripts'), { recursive: true });
        fs.mkdirSync(path.join(hurl, 'types'), { recursive: true });
        fs.writeFileSync(path.join(hurl, 'jsconfig.json'), JSCONFIG);
        fs.copyFileSync(path.join(__dirname, '..', '..', 'types', 'hurl.d.ts'), path.join(hurl, 'types', 'hurl.d.ts'));
        fs.writeFileSync(path.join(hurl, 'types', 'project.d.ts'), projectTypes({ host: 'x' }, ['token'], []));
        const a = path.join(hurl, 'scripts', 'a.js');
        const b = path.join(hurl, 'scripts', 'b.js');
        fs.writeFileSync(a, [
            'const names = response.json();',
            'request.headers.set("Authorization", `Bearer ${secrets.get("token")}`);',
            'vars.set("n", hurl.newUuid());',
            'test("ok", () => expect(response.status).toBe(200));',
            'if (event.canRetry) retry({ vars: { n: 1 } }); else skip("no");',
            '/** @type {string} */',
            'const wrong = response.status;',
            ''
        ].join('\n'));
        // The same top-level name in another script is fine: each file is its own module.
        fs.writeFileSync(b, 'const names = [1];\nconsole.log(names, profile, steps, cookies, project.variables, run.phase);\n');
        const config = ts.parseJsonConfigFileContent(JSON.parse(JSCONFIG), ts.sys, hurl);
        const program = ts.createProgram(config.fileNames, config.options);
        const mine = [a, b].map((f) => f.replace(/\\/g, '/'));
        const messages = ts.getPreEmitDiagnostics(program)
            .filter((d) => d.file && mine.includes(d.file.fileName))
            .map((d) => `${path.basename(d.file!.fileName)}:${d.file!.getLineAndCharacterOfPosition(d.start!).line + 1}: ${ts.flattenDiagnosticMessageText(d.messageText, ' ')}`);
        assert.strictEqual(messages.length, 1, messages.join('\n'));
        assert.match(messages[0], /^a\.js:7: Type 'number' is not assignable to type 'string'/);
        fs.rmSync(root, { recursive: true, force: true });
    });

    it('types the whole hook API: request, response, cookies, project, built-ins and run', () => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-api-'));
        const hurl = path.join(root, '.hurl');
        fs.mkdirSync(path.join(hurl, 'scripts'), { recursive: true });
        fs.mkdirSync(path.join(hurl, 'types'), { recursive: true });
        fs.writeFileSync(path.join(hurl, 'jsconfig.json'), JSCONFIG);
        fs.copyFileSync(path.join(__dirname, '..', '..', 'types', 'hurl.d.ts'), path.join(hurl, 'types', 'hurl.d.ts'));
        fs.writeFileSync(path.join(hurl, 'types', 'project.d.ts'), projectTypes({ host: 'http://x', page: '1' }, ['api_key'], []));
        const script = path.join(hurl, 'scripts', 'all.js').replace(/\\/g, '/');
        const source = [
            '/** @param {HurlBeforeContext} ctx */',
            'export function before({ request, project, vars, secrets, cookies, hurl, run }) {',
            '    request.headers.set("X-Id", hurl.newUuid());',
            '    request.query.delete("page");',
            '    request.body.set({ at: hurl.newDate(), os: run.os, ci: run.ci });',
            '    request.method = "PUT";',
            '    /** @type {string} */',
            '    const host = project.variables.host;',
            '    vars.persist("seen", project.sources.host ?? "", { local: true });',
            '    secrets.set("api_key", secrets.get("api_key") ?? "");',
            '    cookies.set("theme", "dark", { domain: "example.com", expires: new Date() });',
            '    const c = cookies.find("sid");',
            '    vars.set("x", host + c?.httpOnly + hurl.getEnv("HOME"));',
            '}',
            '/** @param {HurlAfterContext} ctx */',
            'export function after({ request, response, test, expect }) {',
            '    const all = response.headers.getAll("set-cookie");',
            '    const total = response.timings?.total ?? 0;',
            '    const bytes = response.bytes();',
            '    const first = response.redirects[0]?.status;',
            '    test("sent", () => expect(request.headers.get("x-id")).toBeDefined());',
            '    request.headers.set("nope", 1);',
            '    return [all, total, bytes, first, response.cookies[0]?.name, response.certificate?.expire_date];',
            '}',
            ''
        ].join('\n');
        fs.writeFileSync(script, source);
        const config = ts.parseJsonConfigFileContent(JSON.parse(JSCONFIG), ts.sys, hurl);
        const program = ts.createProgram(config.fileNames, config.options);
        const diags = ts.getPreEmitDiagnostics(program).filter((d) => d.file?.fileName === script);
        const messages = diags.map((d) => `${d.file!.getLineAndCharacterOfPosition(d.start!).line + 1}: ${ts.flattenDiagnosticMessageText(d.messageText, ' ')}`);
        // Only the edit of an already sent request is an error.
        assert.strictEqual(messages.length, 1, messages.join('\n'));
        assert.match(messages[0], /^22: Property 'set' does not exist/);

        const files = new Map(config.fileNames.map((f) => [f.replace(/\\/g, '/'), fs.readFileSync(f, 'utf8')]));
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
        const complete = (after: string) => service.getCompletionsAtPosition(script, source.indexOf(after) + after.length, {})?.entries.map((e) => e.name) ?? [];
        for (const [at, expected] of [
            ['project.variables.', ['host', 'page']],
            ['request.headers.', ['set', 'add', 'delete', 'getAll']],
            ['request.body.', ['set', 'json', 'bytes']],
            ['response.', ['version', 'cookies', 'timings', 'redirects', 'certificate', 'bytes']],
            ['hurl.', ['newUuid', 'newDate', 'getEnv']],
            ['run.', ['os', 'ci', 'id', 'phase']],
            ['cookies.', ['get', 'set', 'delete', 'clear', 'all']],
            ['vars.', ['persist', 'source']],
            ['secrets.', ['set', 'names']]
        ] as [string, string[]][]) {
            const names = complete(at);
            for (const n of expected) {
                assert.ok(names.includes(n), `${at} offers ${n}: ${names.join(',')}`);
            }
        }
        const hover = service.getQuickInfoAtPosition(script, source.indexOf('persist(') + 2);
        assert.match(ts.displayPartsToString(hover?.documentation), /\.env\.local/);
        fs.rmSync(root, { recursive: true, force: true });
    });

    it('types hurl.run(), skip(), stop() and onError handlers', () => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-flow-'));
        const hurl = path.join(root, '.hurl');
        fs.mkdirSync(path.join(hurl, 'scripts'), { recursive: true });
        fs.mkdirSync(path.join(hurl, 'types'), { recursive: true });
        fs.writeFileSync(path.join(hurl, 'jsconfig.json'), JSCONFIG);
        fs.copyFileSync(path.join(__dirname, '..', '..', 'types', 'hurl.d.ts'), path.join(hurl, 'types', 'hurl.d.ts'));
        fs.writeFileSync(path.join(hurl, 'types', 'project.d.ts'), projectTypes({}, [], []));
        const script = path.join(hurl, 'scripts', 'flow.js').replace(/\\/g, '/');
        const source = [
            '/** @param {HurlBeforeContext} ctx */',
            'export function before({ hurl, vars, skip }) {',
            '    for (const id of [1, 2]) {',
            '        const r = hurl.run("items.hurl", { vars: { id }, key: id });',
            '        /** @type {number} */',
            '        const n = r.steps.length + r.exitCode;',
            '        vars.set("last", String(r.captures.id ?? r.step("get")?.httpStatus ?? n));',
            '    }',
            '    if (vars.get("off")) skip("feature off");',
            '    hurl.stop("done");',
            '}',
            '/** @param {HurlErrorContext} ctx */',
            'export function onError({ event, response }) {',
            '    if (event.kind === "httpError" && event.attempt <= event.maxRetries) return { action: "retry", vars: { wait: 1 } };',
            '    if (response?.status === 404) return "skip";',
            '    return "continue";',
            '}',
            '/** @param {HurlAfterContext} ctx */',
            'export function after({ skip }) { return skip; }',
            ''
        ].join('\n');
        fs.writeFileSync(script, source);
        const config = ts.parseJsonConfigFileContent(JSON.parse(JSCONFIG), ts.sys, hurl);
        const program = ts.createProgram(config.fileNames, config.options);
        const messages = ts.getPreEmitDiagnostics(program).filter((d) => d.file?.fileName === script)
            .map((d) => `${d.file!.getLineAndCharacterOfPosition(d.start!).line + 1}: ${ts.flattenDiagnosticMessageText(d.messageText, ' ')}`);
        // skip() is for before hooks only.
        assert.strictEqual(messages.length, 1, messages.join('\n'));
        assert.match(messages[0], /^19: Property 'skip' does not exist/);
        fs.rmSync(root, { recursive: true, force: true });
    });
});
