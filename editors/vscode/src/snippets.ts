import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';

interface SnippetDef {
    prefix?: string | string[];
    body?: string | string[];
    description?: string;
}

/** Whether snippets fit at this point: only a word typed at the start of a line, not inside a query or value. */
export function snippetContext(textBeforeCursor: string): boolean {
    return /^\s*[A-Za-z]*$/.test(textBeforeCursor);
}

/**
 * Hurl snippets (snippets/hurl.json), offered only where a new request or section can
 * start. Contributed snippets would show everywhere, including inside `jsonpath "$.`.
 */
export function registerSnippets(extensionPath: string): vscode.Disposable {
    let defs: [string, SnippetDef][] = [];
    try {
        defs = Object.entries(JSON.parse(fs.readFileSync(path.join(extensionPath, 'snippets', 'hurl.json'), 'utf8')) as Record<string, SnippetDef>)
            .filter(([, d]) => d && d.prefix && d.body);
    } catch {
        // No snippets.
    }
    return vscode.languages.registerCompletionItemProvider({ language: 'hurl' }, {
        provideCompletionItems(doc, pos) {
            if (!snippetContext(doc.lineAt(pos.line).text.slice(0, pos.character))) {
                return [];
            }
            return defs.flatMap(([name, d]) => [d.prefix!].flat().map((prefix) => {
                const item = new vscode.CompletionItem(prefix, vscode.CompletionItemKind.Snippet);
                item.insertText = new vscode.SnippetString([d.body!].flat().join('\n'));
                item.detail = name;
                item.documentation = d.description;
                return item;
            }));
        }
    });
}
