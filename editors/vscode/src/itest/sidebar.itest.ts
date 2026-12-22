import * as assert from 'assert';
import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import type { HurlExtensionApi } from '../extension';
import { eventually } from './helpers';
import { startMockApi } from './mockApi';
import { Prompts } from './prompts';

/**
 * The start page (walkthrough) and every Hurl sidebar view, as a new user meets them:
 * each walkthrough step, each view at rest, after a run, and its title bar and menus.
 *
 * Set HURL_ITEST_SHOTS to a folder to save a screenshot at each checkpoint.
 */
describe('Start page and sidebar', function () {
    this.timeout(120000);
    const prompts = new Prompts();
    let api: HurlExtensionApi;
    let mock: Awaited<ReturnType<typeof startMockApi>>;

    const ws = () => vscode.workspace.workspaceFolders![0].uri.fsPath;
    const f = (...p: string[]) => path.join(ws(), ...p);
    const exec = <T = unknown>(id: string, ...args: unknown[]) => vscode.commands.executeCommand<T>(id, ...args);
    const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
    const shot = async (name: string, settle = 1500) => {
        const dir = process.env.HURL_ITEST_SHOTS;
        if (!dir) {
            return;
        }
        await sleep(settle);
        fs.mkdirSync(dir, { recursive: true });
        try {
            execFileSync('import', ['-window', 'root', path.join(dir, `${name}.png`)]);
        } catch (err) {
            console.log(`screenshot ${name} failed: ${err}`);
        }
    };
    const pkg = () => JSON.parse(fs.readFileSync(path.join(__dirname, '../../package.json'), 'utf8'));

    before(async () => {
        mock = await startMockApi();
        const settings = f('.hurl', 'settings.json');
        fs.writeFileSync(settings, fs.readFileSync(settings, 'utf8').replace('http://127.0.0.1:8787', mock.url));
        const ext = vscode.extensions.getExtension<HurlExtensionApi>('schroeder247.hurl')!;
        api = await ext.activate();
        prompts.install();
        // Title-bar buttons visible without hovering, and the editor area at full width.
        await vscode.workspace.getConfiguration('workbench').update('view.alwaysShowHeaderActions', true, vscode.ConfigurationTarget.Global);
        await exec('workbench.action.closeAuxiliaryBar');
        await exec('notifications.clearAll');
    });

    after(() => {
        prompts.uninstall();
        mock.close();
    });

    /** Clicks a screen point (X11), for menus no command can open; skipped without xdotool. */
    const click = async (x: number, y: number) => {
        try {
            execFileSync('xdotool', ['mousemove', String(x), String(y), 'click', '1']);
            await sleep(600);
            return true;
        } catch {
            return false;
        }
    };
    const key = (k: string) => {
        try {
            execFileSync('xdotool', ['key', k]);
        } catch {
            // No xdotool: nothing was opened.
        }
    };
    it('walks through every start page step', async () => {
        const steps: { id: string }[] = pkg().contributes.walkthroughs[0].steps;
        await sleep(2000);
        await exec('hurl.gettingStarted');
        await exec('notifications.hideToasts');
        await shot('walkthrough-00');
        for (const [i, step] of steps.entries()) {
            await exec('walkthroughs.selectStep', step.id);
            await exec('notifications.hideToasts');
            await shot(`walkthrough-${String(i + 1).padStart(2, '0')}-${step.id}`);
        }
        // The cheat sheet's "All Hurl Commands" button opens the palette filtered to Hurl.
        prompts.uninstall();
        if (await click(743, 870)) {
            await shot('walkthrough-09-all-commands', 600);
            await exec('workbench.action.closeQuickOpen');
        }
        prompts.install();
        await exec('workbench.action.closeAllEditors');
    });

    /** The view/title entries of a view that add something. */
    const addButtons = (view: string) => {
        const p = pkg().contributes;
        const icon = (cmd: string) => p.commands.find((c: { command: string; icon?: string }) => c.command === cmd)?.icon ?? '';
        return (p.menus['view/title'] as { command?: string; submenu?: string; when: string; group?: string }[])
            .filter((m) => (m.group ?? '').startsWith('navigation'))
            .filter((m) => m.when === `view == ${view}` || (m.when.includes('view =~') && new RegExp(m.when.split('view =~ /')[1].split('/')[0]).test(view)))
            .filter((m) => m.submenu === 'hurl.add' || /\$\((add|new-file|new-folder|file-add)\)/.test(icon(m.command ?? '')));
    };

    it('has one Add button per view, a drop-down with every add action', async () => {
        for (const view of ['hurl.requests', 'hurl.variables', 'hurl.scripts', 'hurl.cookies']) {
            assert.deepStrictEqual(addButtons(view).map((m) => m.submenu ?? m.command), ['hurl.add'], view);
        }
        assert.strictEqual(addButtons('hurl.responses').length, 0);
        const inMenu = (pkg().contributes.menus['hurl.add'] as { command: string }[]).map((m) => m.command);
        const all = await vscode.commands.getCommands(true);
        for (const c of inMenu) {
            assert.ok(all.includes(c), `${c} is registered`);
        }
        assert.ok(inMenu.length >= 8, inMenu.join());
    });

    it('pass 1: a project before any run', async () => {
        await exec('workbench.action.closeAllEditors');
        await exec('workbench.view.extension.hurl');
        await exec('hurl.requests.focus');
        await exec('notifications.hideToasts');
        await shot('sidebar-p1-rest');
        // The Add drop-downs (coordinates of the 1440x900 test window).
        if (await click(327, 157)) {
            await shot('sidebar-p1-add-requests', 400);
            key('Escape');
        }
        if (await click(375, 356)) {
            await shot('sidebar-p1-add-variables', 400);
            key('Escape');
        }
        // The palette's Add quick pick, shown for real (not answered by the test).
        prompts.uninstall();
        void exec('hurl.add');
        await shot('sidebar-p1-add-palette', 900);
        await exec('workbench.action.closeQuickOpen');
        await sleep(300);
        prompts.install();
    });

    it('pass 2: after runs, one passing and one failing', async () => {
        await vscode.window.showTextDocument(vscode.Uri.file(f('bodies.hurl')));
        await exec('hurl.runFile');
        await eventually('a run', () => api.lastRun()?.file.endsWith('bodies.hurl') ? api.lastRun() : undefined, 60000);
        await vscode.window.showTextDocument(vscode.Uri.file(f('failing.hurl')));
        const before = api.lastRun();
        await exec('hurl.runFile');
        await eventually('a second run', () => (api.lastRun() !== before ? api.lastRun() : undefined), 60000);
        await exec('workbench.action.closeAllEditors');
        await exec('hurl.responses.focus');
        await exec('notifications.hideToasts');
        await shot('sidebar-p2-after-runs');
    });

    it('pass 3: adding from the sidebar lands in the right project and shows up', async () => {
        await exec('workbench.action.closeAllEditors');
        prompts.drain();
        // New request: no editor open, one project, so it goes there; an existing name is refused.
        prompts.answer('Request File', 'orders');
        await exec('hurl.add');
        assert.ok(fs.existsSync(f('orders.hurl')), 'orders.hurl created at the project root');
        prompts.answer('Request File', 'orders');
        await assert.rejects(Promise.resolve(exec('hurl.add')), /already exists/);
        prompts.answer('Add Profile', 'staging');
        await exec('hurl.add');
        assert.ok(JSON.parse(fs.readFileSync(f('.hurl', 'settings.json'), 'utf8')).profiles.staging);
        prompts.answer('Add Variable', 'Shared variables', 'api_version', 'v2');
        await exec('hurl.add');
        assert.match(fs.readFileSync(f('.hurl', 'settings.json'), 'utf8'), /api_version/);
        prompts.answer('Script Hook', 'before', 'stamp');
        await exec('hurl.add');
        assert.ok(fs.readdirSync(f('.hurl', 'scripts')).some((n) => n.startsWith('stamp')), 'script created');
        await exec('workbench.action.closeAllEditors');
        await exec('hurl.refreshRequests');
        await exec('hurl.vars.refresh');
        await exec('hurl.variables.focus');
        await exec('notifications.hideToasts');
        await shot('sidebar-p3-added');
        const shown = prompts.drain().shown.filter((s) => s.kind === 'error');
        assert.deepStrictEqual(shown, []);
    });

    it('pass 4: the Log tab says what a hook put in, the Cookies view what set each cookie', async () => {
        await exec('workbench.action.closeAllEditors');
        fs.writeFileSync(f('_login.hurl'), '# @name login\nPOST {{host}}/login\nHTTP 200\n[Captures]\ntoken: jsonpath "$.token"\n');
        fs.writeFileSync(f('.hurl', 'scripts', 'sign.js'), [
            'const login = hurl.run("_login.hurl");',
            'vars.set("token", login.captures.token);',
            'cookies.set("tracking", "t-1", { domain: "127.0.0.1" });',
            'request.headers.set("X-Signature", hurl.hash("sha256", request.body.text()));',
            'request.query.set("page", "2");',
            'request.body.set({ item: "book", qty: 5 });', ''
        ].join('\n'));
        fs.writeFileSync(f('.hurl', 'scripts', 'again.js'), 'if (event.canRetry) retry();\n');
        fs.writeFileSync(f('shop.hurl'), [
            '# @name order', '# @before sign.js', 'POST {{host}}/echo?page=1', 'X-Written: yes', '{"item": "book", "qty": 1}', 'HTTP 200', '',
            '# @name profile', 'GET {{host}}/me', 'HTTP 200', ''
        ].join('\n'));
        await vscode.window.showTextDocument(vscode.Uri.file(f('shop.hurl')));
        const before = api.lastRun();
        await exec('hurl.runFile');
        const run = await eventually('the run', () => (api.lastRun() !== before ? api.lastRun() : undefined), 60000);
        const file = run.files[0];
        assert.ok(file.success, JSON.stringify(file.entries.flatMap((e) => e.asserts)));
        const [order, login] = file.log!.steps;
        assert.deepStrictEqual([order.name, login.name, login.parent], ['order', 'login', order.id]);
        const by = (name: string) => order.sent.find((p) => p.name === name)?.by;
        assert.deepStrictEqual([by('X-Signature')?.script, by('X-Signature')?.line, by('X-Written')?.kind], ['sign.js', 4, 'file']);
        await exec('hurl.responses.openLog', { type: 'entry', file: f('shop.hurl'), entry: file.entries[0], run });
        await exec('notifications.hideToasts');
        await exec('hurl.cookies.focus');
        await shot('sidebar-p4-log-and-cookies', 2500);
        const jar = fs.readFileSync(f('.hurl', 'cache', 'cookies.txt'), 'utf8');
        assert.match(jar, /\ttracking\tt-1/);
        assert.match(jar, /\tsid\ts-123/);
        const shown = prompts.drain().shown.filter((x) => x.kind === 'error');
        assert.deepStrictEqual(shown, []);
    });
});
