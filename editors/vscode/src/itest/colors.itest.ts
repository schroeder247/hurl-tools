import * as assert from 'assert';
import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { eventuallyAsync } from './helpers';

/**
 * Syntax colors in real VS Code: the language server's semantic tokens reach the editor with
 * Hurl's own token types, and (with HURL_ITEST_SHOTS) a screenshot of the same requests in
 * popular built-in themes, for the visual review of the color scheme.
 */

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** [setting id, file name]. */
const THEMES: [string, string][] = [
    ['Dark Modern', 'dark-modern'],
    ['Light Modern', 'light-modern'],
    ['Dark 2026', 'dark-2026'],
    ['Light 2026', 'light-2026'],
    ['Default High Contrast', 'dark-high-contrast'],
    ['Default High Contrast Light', 'light-high-contrast'],
    ['Monokai', 'monokai'],
    ['Solarized Light', 'solarized-light'],
];

interface Decoded {
    line: number;
    text: string;
    type: string;
    modifiers: string[];
}

function decode(doc: vscode.TextDocument, legend: vscode.SemanticTokensLegend, tokens: vscode.SemanticTokens): Decoded[] {
    const out: Decoded[] = [];
    let line = 0;
    let char = 0;
    const d = tokens.data;
    for (let i = 0; i < d.length; i += 5) {
        line += d[i];
        char = d[i] === 0 ? char + d[i + 1] : d[i + 1];
        const text = doc.lineAt(line).text.substring(char, char + d[i + 2]);
        const modifiers = legend.tokenModifiers.filter((_, bit) => d[i + 4] & (1 << bit));
        out.push({ line, text, type: legend.tokenTypes[d[i + 3]], modifiers });
    }
    return out;
}

describe('Syntax colors', function () {
    this.timeout(120000);
    const ws = vscode.workspace.workspaceFolders![0].uri.fsPath;
    let doc: vscode.TextDocument;

    before(async () => {
        await vscode.extensions.getExtension('schroeder247.hurl')!.activate();
        const config = vscode.workspace.getConfiguration();
        await config.update('editor.minimap.enabled', false, vscode.ConfigurationTarget.Global);
        await config.update('editor.fontSize', 14, vscode.ConfigurationTarget.Global);
        await config.update('workbench.activityBar.location', 'hidden', vscode.ConfigurationTarget.Global);
        await config.update('breadcrumbs.enabled', false, vscode.ConfigurationTarget.Global);
        await config.update('git.openRepositoryInParentFolders', 'never', vscode.ConfigurationTarget.Global);
        if (process.env.HURL_ITEST_NO_SEMANTIC) {
            await config.update('editor.semanticHighlighting.enabled', false, vscode.ConfigurationTarget.Global);
        }
        doc = await vscode.workspace.openTextDocument(path.join(ws, 'requests.hurl'));
        await vscode.window.showTextDocument(doc);
        await vscode.commands.executeCommand('workbench.action.closeSidebar');
        await vscode.commands.executeCommand('workbench.action.closePanel');
        await vscode.commands.executeCommand('workbench.action.closeAuxiliaryBar');
    });

    it('the language server sends Hurl semantic tokens', async function () {
        if (process.env.HURL_ITEST_NO_SEMANTIC) {
            this.skip();
        }
        const legend = await eventuallyAsync('semantic legend', async () =>
            vscode.commands.executeCommand<vscode.SemanticTokensLegend>('vscode.provideDocumentSemanticTokensLegend', doc.uri));
        assert.ok(legend.tokenTypes.includes('hurlFilter'), JSON.stringify(legend));
        const tokens = await eventuallyAsync('semantic tokens', async () => {
            const t = await vscode.commands.executeCommand<vscode.SemanticTokens>('vscode.provideDocumentSemanticTokens', doc.uri);
            return t && t.data.length ? t : undefined;
        });
        const toks = decode(doc, legend, tokens);
        const find = (line: number, text: string) => toks.filter((t) => t.line === line && t.text === text);
        // `jsonpath "$.user" jsonpath "$.name"`: a query, then a filter of the same name.
        assert.deepStrictEqual(find(16, 'jsonpath').map((t) => t.type), ['hurlQuery', 'hurlFilter']);
        assert.deepStrictEqual(find(15, 'count').map((t) => t.type), ['hurlFilter']);
        assert.deepStrictEqual(find(15, '>=').map((t) => t.type), ['hurlPredicate']);
        assert.deepStrictEqual(find(3, 'newUuid').map((t) => t.type), ['hurlFunction']);
        assert.deepStrictEqual(find(1, 'host').map((t) => [t.type, t.modifiers]), [['hurlVariable', []]]);
        assert.deepStrictEqual(find(11, 'token').map((t) => [t.type, t.modifiers]), [['hurlVariable', ['declaration']]]);
        // Used after its capture: a value from a previous response.
        assert.deepStrictEqual(find(21, 'token').map((t) => [t.type, t.modifiers]), [['hurlVariable', ['captured']]]);
        assert.deepStrictEqual(find(20, 'user_id').map((t) => t.modifiers), [['captured']]);
        // Comments get nothing.
        assert.strictEqual(toks.filter((t) => t.line === 0).length, 0);
    });

    it('shows the anatomy of each request: headings and folding', async () => {
        const lenses = await eventuallyAsync('headings', async () => {
            const all = await vscode.commands.executeCommand<vscode.CodeLens[]>('vscode.executeCodeLensProvider', doc.uri);
            const h = all.filter((l) => l.command && !l.command.command);
            return h.length ? h : undefined;
        });
        const headings = lenses.map((l) => `${l.range.start.line} ${l.command!.title}`).sort((a, b) => parseInt(a) - parseInt(b));
        assert.deepStrictEqual(headings, ['2 Headers', '4 Body · JSON', '9 Response', '21 Headers', '29 Response']);
        const folds = await vscode.commands.executeCommand<vscode.FoldingRange[]>('vscode.executeFoldingRangeProvider', doc.uri);
        const has = (s: number, e: number) => folds.some((f) => f.start === s && f.end === e);
        assert.ok(has(1, 17), 'first request folds');
        assert.ok(has(4, 8), 'JSON body folds');
        assert.ok(has(9, 17), 'response folds with its sections');
        assert.ok(has(23, 25), '[Query] folds');
    });

    it('screenshots in popular themes', async function () {
        const dir = process.env.HURL_ITEST_SHOTS;
        if (!dir) {
            this.skip();
        }
        fs.mkdirSync(dir!, { recursive: true });
        const editor = vscode.window.activeTextEditor!;
        editor.selection = new vscode.Selection(0, 0, 0, 0);
        for (const [theme, file] of THEMES) {
            await vscode.workspace.getConfiguration().update('workbench.colorTheme', theme, vscode.ConfigurationTarget.Global);
            await sleep(2500);
            await vscode.commands.executeCommand('notifications.clearAll');
            await sleep(300);
            const name = `${process.env.HURL_ITEST_SHOT_PREFIX ?? ''}${file}.png`;
            try {
                execFileSync('import', ['-window', 'root', path.join(dir!, name)]);
            } catch (err) {
                console.log(`screenshot ${name} failed: ${err}`);
            }
        }
    });
});
