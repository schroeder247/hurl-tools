import * as vscode from 'vscode';
import { capturedNames, closest, moveQueryToSection, predicateTypo } from './fixes';
import { projectRoot } from './run';
import { collectVariables } from './scripts';

const UNDEFINED = /^Variable `([^`]+)` is used but not defined/;
const OLD_NAME = /^`\w+` is an older name of the `(\w+)` filter\./;

/**
 * Quick fixes for the language server's diagnostics in .hurl files: a misspelled variable
 * ("Change to {{host}}", or define it in .env, settings.json or the keychain) and a
 * misspelled predicate ("Change to exists").
 */
export class HurlQuickFixes implements vscode.CodeActionProvider {
    static readonly kinds = [vscode.CodeActionKind.QuickFix, vscode.CodeActionKind.RefactorRewrite];

    provideCodeActions(doc: vscode.TextDocument, range: vscode.Range, context: vscode.CodeActionContext): vscode.CodeAction[] {
        const actions: vscode.CodeAction[] = [];
        const encoding = context.diagnostics.filter((d) => d.code === 'L006' || /Move the query parameters to \[Query\]/.test(d.message));
        const move = moveQueryAction(doc, range.start.line, encoding);
        if (move) {
            actions.push(move);
        }
        for (const d of context.diagnostics) {
            const undefinedVar = UNDEFINED.exec(d.message);
            if (undefinedVar) {
                actions.push(...this.variableFixes(doc, d, undefinedVar[1]));
            } else if (OLD_NAME.test(d.message)) {
                // `decode` / `format`: older names of charsetDecode / dateFormat.
                const to = OLD_NAME.exec(d.message)![1];
                const a = new vscode.CodeAction(`Change to ${to}`, vscode.CodeActionKind.QuickFix);
                a.edit = new vscode.WorkspaceEdit();
                a.edit.replace(doc.uri, d.range, to);
                a.diagnostics = [d];
                a.isPreferred = true;
                actions.push(a);
            } else if (d.message.startsWith('Invalid predicate')) {
                const line = doc.lineAt(d.range.start.line);
                const typo = predicateTypo(line.text);
                if (typo) {
                    const a = new vscode.CodeAction(`Change to ${typo.fix}`, vscode.CodeActionKind.QuickFix);
                    a.edit = new vscode.WorkspaceEdit();
                    a.edit.replace(doc.uri, new vscode.Range(line.lineNumber, typo.start, line.lineNumber, typo.start + typo.word.length), typo.fix);
                    a.diagnostics = [d];
                    a.isPreferred = true;
                    actions.push(a);
                }
            }
        }
        return actions;
    }

    private variableFixes(doc: vscode.TextDocument, d: vscode.Diagnostic, name: string): vscode.CodeAction[] {
        const root = projectRoot(doc.uri.fsPath);
        const known = [...Object.keys(collectVariables(root)), ...capturedNames(doc.getText())];
        const actions = closest(name, known).slice(0, 3).map((to, i) => {
            const a = new vscode.CodeAction(`Change to {{${to}}}`, vscode.CodeActionKind.QuickFix);
            a.edit = new vscode.WorkspaceEdit();
            const text = doc.getText(d.range);
            const at = text.indexOf(name);
            const start = d.range.start.translate(0, Math.max(at, 0));
            a.edit.replace(doc.uri, at >= 0 ? new vscode.Range(start, start.translate(0, name.length)) : d.range, at >= 0 ? to : `{{${to}}}`);
            a.diagnostics = [d];
            a.isPreferred = i === 0;
            return a;
        });
        const define = (title: string, layer: object) => {
            const a = new vscode.CodeAction(title, vscode.CodeActionKind.QuickFix);
            a.command = { command: 'hurl.var.add', title, arguments: [{ type: 'layer', layer, name }] };
            a.diagnostics = [d];
            return a;
        };
        actions.push(
            define(`Add ${name} to .hurl/.env`, { kind: 'env', root, file: '.env' }),
            define(`Add ${name} to .hurl/settings.json`, { kind: 'settings', root }),
            define(`Store ${name} as a secret`, { kind: 'secrets', root })
        );
        return actions;
    }
}

/** "Move query parameters to [Query]": a quick fix for L006, otherwise a rewrite on any request line with a query. */
function moveQueryAction(doc: vscode.TextDocument, line: number, diagnostics: vscode.Diagnostic[]): vscode.CodeAction | undefined {
    const lines = doc.getText().split(/\r?\n/);
    const edits = moveQueryToSection(lines, line);
    if (!edits) {
        return undefined;
    }
    const fix = diagnostics.length > 0;
    const a = new vscode.CodeAction('Move query parameters to [Query]', fix ? vscode.CodeActionKind.QuickFix : vscode.CodeActionKind.RefactorRewrite);
    a.edit = new vscode.WorkspaceEdit();
    const eol = doc.eol === vscode.EndOfLine.CRLF ? '\r\n' : '\n';
    for (const e of edits) {
        const text = e.text.split('\n').join(eol);
        if (!e.insert) {
            a.edit.replace(doc.uri, doc.lineAt(e.line).range, text);
        } else if (e.line < doc.lineCount) {
            a.edit.insert(doc.uri, new vscode.Position(e.line, 0), text + eol);
        } else {
            a.edit.insert(doc.uri, doc.lineAt(doc.lineCount - 1).range.end, eol + text);
        }
    }
    if (fix) {
        a.diagnostics = diagnostics;
        a.isPreferred = true;
    }
    return a;
}

export function registerQuickFixes(): vscode.Disposable {
    return vscode.languages.registerCodeActionsProvider({ language: 'hurl', scheme: 'file' }, new HurlQuickFixes(), {
        providedCodeActionKinds: HurlQuickFixes.kinds
    });
}

