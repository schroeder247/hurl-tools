import * as fs from 'fs';
import * as vscode from 'vscode';

interface Snippet {
    prefix: string | string[];
    body: string | string[];
    description?: string;
}

/**
 * The extension's snippets as completions of its own. VS Code offers contributed snippets
 * everywhere, a URL included, where Enter on `get` or `token` then rewrites what was
 * typed. `[hurl]` turns those off in the list (Tab still expands a typed prefix), and
 * these are offered only for the first word of a line, where a request or section starts.
 */
export function registerSnippetCompletions(context: vscode.ExtensionContext): void {
    let items: vscode.CompletionItem[] | undefined;
    const load = () => {
        const all = JSON.parse(fs.readFileSync(context.asAbsolutePath('snippets/hurl.json'), 'utf8')) as Record<string, Partial<Snippet> | string>;
        return Object.entries(all).flatMap(([name, s]) => {
            if (typeof s === 'string' || !s.prefix || !s.body) {
                return [];
            }
            const body = Array.isArray(s.body) ? s.body.join('\n') : s.body;
            return [s.prefix].flat().map((prefix) => {
                const item = new vscode.CompletionItem({ label: prefix, description: name }, SNIPPET_KIND);
                item.insertText = new vscode.SnippetString(body);
                item.detail = s.description;
                item.documentation = new vscode.MarkdownString().appendCodeblock(new vscode.SnippetString(body).value.replace(/\$\{\d+:([^}]*)\}|\$\{?\d+\}?/g, '$1'), 'hurl');
                item.sortText = `~${prefix}`; // After what the language server offers.
                return item;
            });
        });
    };
    context.subscriptions.push(vscode.languages.registerCompletionItemProvider({ language: 'hurl' }, {
        provideCompletionItems(doc, position) {
            if (!/^\w*$/.test(doc.lineAt(position.line).text.slice(0, position.character))) {
                return undefined;
            }
            return items ??= load();
        }
    }));
}

/** `editor.snippetSuggestions: none` hides every item of kind Snippet, so ours have another. */
export const SNIPPET_KIND = vscode.CompletionItemKind.Struct;

/** Gives the language server's snippets (a whole JSON body from its schema) that kind too. */
export function showServerSnippets<T extends vscode.CompletionItem[] | vscode.CompletionList | null | undefined>(result: T): T {
    for (const item of Array.isArray(result) ? result : result?.items ?? []) {
        if (item.kind === vscode.CompletionItemKind.Snippet) {
            item.kind = SNIPPET_KIND;
        }
    }
    return result;
}
