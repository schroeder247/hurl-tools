import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { DataFlow, FlowResult } from './dataFlow';
import { pipelineToMermaid } from './model';
import { pipelineFlow } from './pipelineModel';
import { DEFAULT_OPTIONS, PipelineOptions, renderGroupedPipeline } from './pipelineRender';
import { readProfiles } from './profiles';
import { hurlColumn } from './response';
import { entryFailed, projectRoot, ResultStore } from './run';

/** The active profile of a project, from the status bar picker. */
export type ProfileOf = (root: string) => string | undefined;

/**
 * Pipeline view: a file's requests in run order and the data between them, inside the
 * boxes of the workspace levels and project its inputs come from, with the files its
 * hooks call beside it. Blue edges are captured values, green ones values set by script
 * hooks, orange ones cookies, dashed grey ones `hurl.run` calls; inputs flow from the
 * level that defines them, in that level's colour. It updates as you type, follows the
 * active profile and colours requests by their last result. Click anything to open what
 * defines it; right-click for Open in Editor and Reveal in Explorer.
 */
export class PipelinePanel {
    private static current: PipelinePanel | undefined;
    private readonly subs: vscode.Disposable[] = [];
    private readonly expanded = new Set<string>();
    private options: PipelineOptions = { ...DEFAULT_OPTIONS };

    private constructor(
        private readonly panel: vscode.WebviewPanel,
        private doc: vscode.TextDocument,
        private readonly store: ResultStore,
        private readonly profileOf: ProfileOf,
        profileChanged?: vscode.Event<string>
    ) {
        panel.onDidDispose(() => {
            clearTimeout(this.timer);
            this.subs.forEach((s) => s.dispose());
            PipelinePanel.current = undefined;
        });
        panel.webview.onDidReceiveMessage(async (m: { type: string; line?: number; character?: number; file?: string; folder?: string; cmd?: string; key?: string; opt?: string; value?: string }) => {
            if (m.type === 'open') {
                if (m.cmd) {
                    await vscode.commands.executeCommand(m.cmd);
                } else if (m.folder) {
                    await vscode.commands.executeCommand('revealInExplorer', vscode.Uri.file(m.folder));
                } else if (m.file) {
                    await openAt(m.file, m.line, m.character);
                }
            } else if (m.type === 'toggle' && m.key) {
                if (!this.expanded.delete(m.key)) {
                    this.expanded.add(m.key);
                }
                this.render();
            } else if (m.type === 'option' && m.opt) {
                const o = this.options;
                if (m.opt === 'flow' || m.opt === 'calls' || m.opt === 'sources' || m.opt === 'focus') {
                    o[m.opt] = !o[m.opt];
                } else if (m.opt === 'fit-file' || m.opt === 'fit-workspace') {
                    o.fit = m.opt === 'fit-file' ? 'file' : 'workspace';
                } else if (m.opt === 'level') {
                    o.level = m.value === undefined || m.value === '' ? undefined : Number(m.value);
                }
                this.render();
            } else if (m.type === 'profile') {
                await vscode.commands.executeCommand('hurl.selectProfile', projectRoot(this.doc.uri.fsPath));
            } else if (m.type === 'mermaid') {
                await vscode.commands.executeCommand('hurl.copyPipelineMermaid', this.doc.uri);
            }
        });
        this.subs.push(
            vscode.workspace.onDidChangeTextDocument((e) => e.document === this.doc && this.renderSoon()),
            vscode.window.onDidChangeActiveTextEditor((e) => {
                if (e?.document.languageId === 'hurl' && e.document !== this.doc) {
                    void this.follow(e.document);
                }
            }),
            store.onDidChange((file) => path.resolve(file) === path.resolve(this.doc.uri.fsPath) && this.render())
        );
        if (profileChanged) {
            this.subs.push(profileChanged(() => this.render()));
        }
        void this.follow(this.doc);
    }

    static show(doc: vscode.TextDocument, store: ResultStore, profileOf: ProfileOf = () => undefined, profileChanged?: vscode.Event<string>): void {
        if (PipelinePanel.current) {
            void PipelinePanel.current.follow(doc);
            PipelinePanel.current.panel.reveal(undefined, true);
            return;
        }
        const panel = vscode.window.createWebviewPanel('hurl.pipeline', 'Hurl Pipeline', { viewColumn: hurlColumn(), preserveFocus: true }, { enableScripts: true });
        panel.iconPath = new vscode.ThemeIcon('type-hierarchy');
        PipelinePanel.current = new PipelinePanel(panel, doc, store, profileOf, profileChanged);
    }

    /** Shows another file. A notebook cell is one request of its file: that file is shown. */
    private async follow(doc: vscode.TextDocument): Promise<void> {
        this.doc = doc.uri.scheme === 'vscode-notebook-cell' ? await vscode.workspace.openTextDocument(vscode.Uri.file(doc.uri.fsPath)) : doc;
        this.render();
    }

    private timer: NodeJS.Timeout | undefined;
    private shown = '';

    /** Draws once typing pauses: the whole page changes each time. */
    private renderSoon(): void {
        clearTimeout(this.timer);
        this.timer = setTimeout(() => this.render(), 200);
    }

    private render(): void {
        clearTimeout(this.timer);
        const file = this.doc.uri.fsPath;
        const root = projectRoot(file);
        const profile = this.profileOf(root);
        const flow = dataFlowOf(this.doc.getText(), file, this.store, profile);
        const results = this.store.forFile(file);
        const state = new Map<number, 'ok' | 'ko'>();
        for (const n of flow.nodes) {
            const r = results?.get(n.line + 1);
            if (r) {
                state.set(n.index, entryFailed(r) ? 'ko' : 'ok');
            }
        }
        this.panel.title = `Pipeline: ${path.basename(file)}`;
        const page = (nonce: string) => renderGroupedPipeline(flow, {
            file,
            fileLabel: path.basename(file),
            profile,
            profiles: readProfiles(root),
            state,
            expanded: this.expanded,
            options: this.options,
            hasSettings: (dir) => fs.existsSync(path.join(dir, '.hurl', 'settings.json'))
        }, nonce);
        // An edit that changes nothing here leaves the page, and what is selected in it, alone.
        const now = page('');
        if (now !== this.shown) {
            this.shown = now;
            this.panel.webview.html = page(Math.random().toString(36).slice(2));
        }
    }
}

/** Opens a file at a 0-based line, beside the pipeline. */
export async function openAt(file: string, line?: number, character = 0): Promise<void> {
    const ed = await vscode.window.showTextDocument(vscode.Uri.file(file), { viewColumn: vscode.ViewColumn.One });
    if (line !== undefined) {
        const pos = new vscode.Position(line, character);
        ed.selection = new vscode.Selection(pos, pos);
        ed.revealRange(new vscode.Range(pos, pos), vscode.TextEditorRevealType.InCenter);
    }
}

/** The data flow of a .hurl file, with its workspace levels, variable sources, called files and last results. */
export function dataFlowOf(text: string, file: string, store?: ResultStore, profile?: string): DataFlow {
    const results = store?.forFile(file);
    return pipelineFlow(text, file, projectRoot(file), profile, (line1) => results?.get(line1) as unknown as FlowResult | undefined);
}

export { pipelineToMermaid };
