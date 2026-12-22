/**
 * Two tools for VS Code's agents that only the editor can answer: the request under the
 * cursor, and showing a request's latest response in the response viewer. Everything that
 * works on files and the network is in the MCP server (`hurl-tools mcp`, see mcp.ts).
 *
 * The Language Model tools API arrived in VS Code 1.95; on older versions this does nothing.
 */
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { LM_TOOL_CURRENT, LM_TOOL_SHOW, findRequestLine, requestAt } from './lmToolsModel';
import { parseJson } from './json';
import { ResponsePanel } from './response';
import { projectRoot, ResultStore } from './run';
import { CacheEntry, fromCache } from './sidebar';

interface LmApi {
    registerTool(name: string, tool: {
        invoke(options: { input: unknown }, token: vscode.CancellationToken): Promise<unknown>;
        prepareInvocation?(options: { input: unknown }): unknown;
    }): vscode.Disposable;
}
type ResultCtor = new (parts: unknown[]) => unknown;
type TextPartCtor = new (value: string) => unknown;

export function registerLmTools(
    context: vscode.ExtensionContext,
    store: ResultStore,
    profileFor: (file: string) => string | undefined
): void {
    const api = vscode as unknown as { lm?: Partial<LmApi>; LanguageModelToolResult?: ResultCtor; LanguageModelTextPart?: TextPartCtor };
    const Result = api.LanguageModelToolResult;
    const TextPart = api.LanguageModelTextPart;
    if (!api.lm?.registerTool || !Result || !TextPart) {
        return;
    }
    const reply = (value: unknown) =>
        new Result([new TextPart(typeof value === 'string' ? value : JSON.stringify(value, null, 2))]);
    const rel = (file: string) => vscode.workspace.asRelativePath(file, true);

    context.subscriptions.push(
        api.lm.registerTool(LM_TOOL_CURRENT, {
            async invoke() {
                const editor = vscode.window.activeTextEditor;
                const doc = editor?.document;
                if (!editor || !doc || doc.languageId !== 'hurl') {
                    return reply('No .hurl file is open in the active editor.');
                }
                const r = requestAt(doc.getText(), editor.selection.active.line);
                if (!r) {
                    return reply(`${rel(doc.uri.fsPath)} has no request at the cursor.`);
                }
                const selected = editor.selection.isEmpty ? undefined : doc.getText(editor.selection);
                return reply({
                    file: rel(doc.uri.fsPath),
                    unsaved: doc.isDirty,
                    profile: doc.uri.scheme === 'file' ? profileFor(doc.uri.fsPath) ?? null : null,
                    ...r,
                    ...(selected ? { selection: selected } : {})
                });
            }
        }),
        api.lm.registerTool(LM_TOOL_SHOW, {
            prepareInvocation() {
                return { invocationMessage: 'Opening the response in the Hurl response viewer' };
            },
            async invoke(options) {
                const input = (options.input ?? {}) as { file?: string; line?: number; name?: string };
                const editor = vscode.window.activeTextEditor;
                let file: string | undefined;
                if (input.file) {
                    const folder = vscode.workspace.workspaceFolders?.find((f) => fs.existsSync(path.join(f.uri.fsPath, input.file!)));
                    file = path.isAbsolute(input.file) ? input.file : folder ? path.join(folder.uri.fsPath, input.file) : undefined;
                    // Only files in this workspace.
                    if (file && !vscode.workspace.getWorkspaceFolder(vscode.Uri.file(file))) {
                        file = undefined;
                    }
                } else if (editor?.document.languageId === 'hurl' && editor.document.uri.scheme === 'file') {
                    file = editor.document.uri.fsPath;
                }
                if (!file || !fs.existsSync(file)) {
                    return reply('Pass `file` (relative to the workspace), or open the .hurl file in the editor.');
                }
                // Results follow unsaved edits, so lines are those of the open editor.
                const text = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === file)?.getText() ?? fs.readFileSync(file, 'utf8');
                const line = input.line === undefined && input.name === undefined && !input.file && editor
                    ? (requestAt(text, editor.selection.active.line)?.line)
                    : findRequestLine(text, input);
                if (line === undefined) {
                    return reply(input.name ? `No request named ${input.name} in ${rel(file)}.` : `No request found in ${rel(file)}.`);
                }
                let entry = store.get(file, line);
                if (!entry) {
                    const root = projectRoot(file);
                    const cache = path.join(root, '.hurl', 'cache', `${path.relative(root, file)}.json`);
                    try {
                        const doc = parseJson(fs.readFileSync(cache, 'utf8')) as { entries?: CacheEntry[] };
                        const e = doc.entries?.find((x) => x.line === line);
                        entry = e ? fromCache(e) : undefined;
                    } catch {
                        entry = undefined;
                    }
                }
                if (!entry) {
                    return reply(`The request at ${rel(file)}:${line} has no result yet. Run it first (hurl_run), then show it.`);
                }
                ResponsePanel.show({ file, line, result: entry }, false);
                const status = entry.calls.at(-1)?.response.status;
                return reply(`Opened the response of ${rel(file)}:${line}${status ? ` (HTTP ${status})` : ''} in the response viewer.`);
            }
        })
    );
}
