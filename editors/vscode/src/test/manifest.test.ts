import * as assert from 'assert';
import * as fs from 'fs';
import * as path from 'path';

/**
 * Rules for the commands in package.json, so a new command can't ship half-wired:
 * named and grouped in the Command Palette, shown there only where it can work, and
 * reachable somewhere. The integration suite (src/itest/commands.itest.ts) runs each one.
 */

interface Command { command: string; title?: string; category?: string }
interface MenuItem { command?: string; submenu?: string; when?: string }

const pkg = JSON.parse(fs.readFileSync(path.resolve(__dirname, '../../package.json'), 'utf8'));
const commands: Command[] = pkg.contributes.commands;
const menus: Record<string, MenuItem[]> = pkg.contributes.menus;
const palette = new Map((menus.commandPalette ?? []).map((m) => [m.command!, m.when]));

/** Commands that work anywhere, even before a workspace has Hurl files. */
const ANYWHERE = ['hurl.initProject', 'hurl.gettingStarted', 'hurl.newScratch'];

describe('package.json commands', () => {
    it('each has a "Hurl" category and a title in title case', () => {
        for (const c of commands) {
            assert.strictEqual(c.category, 'Hurl', `${c.command} category`);
            assert.ok(c.title && /^[A-Z]/.test(c.title), `${c.command} title "${c.title}"`);
        }
    });

    it('each has a when clause for the Command Palette, unless it works anywhere', () => {
        for (const c of commands) {
            if (ANYWHERE.includes(c.command)) {
                assert.ok(!palette.has(c.command) || !palette.get(c.command), `${c.command} should show everywhere`);
                continue;
            }
            assert.ok(palette.get(c.command), `${c.command} has no commandPalette "when": it would show in every workspace`);
        }
    });

    it('shows no two commands with the same title in the Command Palette', () => {
        const visible = commands.filter((c) => palette.get(c.command) !== 'false');
        const seen = new Map<string, string>();
        for (const c of visible) {
            assert.ok(!seen.has(c.title!), `${c.command} and ${seen.get(c.title!)} are both "Hurl: ${c.title}"`);
            seen.set(c.title!, c.command);
        }
    });

    it('puts each command hidden from the Command Palette in a menu, view or keybinding', () => {
        const used = new Set<string>([
            ...Object.entries(menus).filter(([k]) => k !== 'commandPalette').flatMap(([, items]) => items.map((m) => m.command!).filter(Boolean)),
            ...(pkg.contributes.keybindings ?? []).map((k: { command: string }) => k.command)
        ]);
        // Commands that a tree item or CodeLens runs on click, rather than from a menu.
        const src = fs.readdirSync(path.resolve(__dirname, '../../src')).filter((f) => f.endsWith('.ts'))
            .map((f) => fs.readFileSync(path.resolve(__dirname, '../../src', f), 'utf8')).join('\n');
        for (const c of commands.filter((x) => palette.get(x.command) === 'false')) {
            assert.ok(used.has(c.command) || src.includes(`command: '${c.command}'`), `${c.command} is hidden from the Command Palette and in no menu`);
        }
    });

    it('uses no command id that VS Code generates for a view', () => {
        const views: string[] = Object.values(pkg.contributes.views as Record<string, { id: string }[]>).flat().map((v) => v.id);
        for (const c of commands) {
            for (const v of views) {
                assert.ok(!/^\.(focus|open|resetViewLocation|toggleVisibility|removeView)$/.test(c.command.slice(v.length)) || !c.command.startsWith(`${v}.`),
                    `${c.command} clashes with the command VS Code adds for the ${v} view`);
            }
        }
    });

    it('refers only to commands it contributes', () => {
        const ids = new Set(commands.map((c) => c.command));
        for (const [where, items] of Object.entries(menus)) {
            for (const m of items) {
                if (m.command) {
                    assert.ok(ids.has(m.command) || !m.command.startsWith('hurl.'), `${where} refers to ${m.command}`);
                }
            }
        }
        for (const k of pkg.contributes.keybindings ?? []) {
            assert.ok(ids.has(k.command), `keybinding for ${k.command}`);
        }
    });
});

describe('snippets', () => {
    it('are contributed, so Tab completion expands them', () => {
        const snippets: { language: string; path: string }[] = pkg.contributes.snippets;
        const hurl = snippets.find((s) => s.language === 'hurl');
        assert.ok(hurl, 'contributes.snippets has hurl');
        assert.strictEqual(pkg.contributes.configurationDefaults?.['[hurl]']?.['editor.tabCompletion'], 'onlySnippets', 'Tab expands a typed prefix in .hurl files');
        assert.ok(fs.existsSync(path.resolve(__dirname, '../..', hurl.path)), hurl.path);
    });
    it('have word prefixes, so none is picked over a completion after a symbol like {{', () => {
        const snippets = JSON.parse(fs.readFileSync(path.resolve(__dirname, '../../snippets/hurl.json'), 'utf8')) as Record<string, { prefix?: string | string[] }>;
        for (const [name, def] of Object.entries(snippets)) {
            for (const prefix of [def.prefix ?? []].flat()) {
                assert.match(prefix, /^[A-Za-z][\w-]*$/, `${name}: "${prefix}"`);
            }
        }
    });
});
