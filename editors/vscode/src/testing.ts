import * as path from 'path';
import * as vscode from 'vscode';
import { entryLabel, parseEntries } from './model';
import { formatRun } from './logFormat';
import { firstError, HurlEntryResult, ResultStore, runHurl, RunResult } from './run';
import { ToolCommand } from './server';

const FILE_GLOB = '**/*.hurl';
const EXCLUDE = '{**/node_modules/**,**/.git/**,**/target/**}';

/**
 * Test Explorer integration: every .hurl file is a test, every entry in it a child test.
 * Run, Debug and per-profile run profiles; failed asserts show inline at their line.
 */
export class HurlTestController implements vscode.Disposable {
    readonly controller: vscode.TestController;
    private readonly disposables: vscode.Disposable[] = [];

    constructor(
        private readonly tool: () => ToolCommand,
        private readonly store: ResultStore,
        private readonly profile: (file: string) => string | undefined
    ) {
        const c = vscode.tests.createTestController('hurl', 'Hurl');
        this.controller = c;

        c.resolveHandler = async (item) => {
            if (!item) {
                await this.discoverWorkspace();
            } else {
                await this.refreshFile(item.uri!);
            }
        };
        c.refreshHandler = () => this.discoverWorkspace();

        c.createRunProfile('Run', vscode.TestRunProfileKind.Run, (req, token) => this.run(req, token), true);
        c.createRunProfile('Debug', vscode.TestRunProfileKind.Debug, (req) => this.debug(req), true);

        const watcher = vscode.workspace.createFileSystemWatcher(FILE_GLOB);
        watcher.onDidCreate((uri) => this.refreshFile(uri));
        watcher.onDidChange((uri) => this.refreshFile(uri));
        watcher.onDidDelete((uri) => c.items.delete(uri.toString()));
        this.disposables.push(
            watcher,
            vscode.workspace.onDidChangeTextDocument((e) => {
                if (e.document.languageId === 'hurl' && e.document.uri.scheme === 'file') {
                    this.updateFromText(e.document.uri, e.document.getText());
                }
            })
        );
    }

    private async discoverWorkspace(): Promise<void> {
        const files = await vscode.workspace.findFiles(FILE_GLOB, EXCLUDE);
        await Promise.all(files.map((f) => this.refreshFile(f)));
    }

    private async refreshFile(uri: vscode.Uri): Promise<void> {
        if (/[\\/](node_modules|\.git|target)[\\/]/.test(uri.fsPath)) {
            return;
        }
        const open = vscode.workspace.textDocuments.find((d) => d.uri.toString() === uri.toString());
        const text = open ? open.getText() : Buffer.from(await vscode.workspace.fs.readFile(uri)).toString('utf8');
        this.updateFromText(uri, text);
    }

    private fileItem(uri: vscode.Uri): vscode.TestItem {
        const id = uri.toString();
        let item = this.controller.items.get(id);
        if (!item) {
            const rel = vscode.workspace.asRelativePath(uri, true);
            item = this.controller.createTestItem(id, path.basename(uri.fsPath), uri);
            item.description = path.dirname(rel) === '.' ? undefined : path.dirname(rel);
            this.controller.items.add(item);
        }
        return item;
    }

    private updateFromText(uri: vscode.Uri, text: string): void {
        const file = this.fileItem(uri);
        const children: vscode.TestItem[] = [];
        for (const e of parseEntries(text)) {
            const child = this.controller.createTestItem(`${uri.toString()}#${e.index}`, `${e.index}. ${entryLabel(e)}`, uri);
            child.range = new vscode.Range(e.line, 0, e.endLine, 0);
            child.sortText = String(e.index).padStart(5, '0');
            children.push(child);
        }
        file.children.replace(children);
    }

    /** Groups requested tests by file: whole files run fully, single entries run up to the last one asked for. */
    private plan(request: vscode.TestRunRequest): Map<vscode.TestItem, vscode.TestItem[] | 'all'> {
        const plan = new Map<vscode.TestItem, vscode.TestItem[] | 'all'>();
        const roots: vscode.TestItem[] = [];
        if (request.include) {
            roots.push(...request.include);
        } else {
            this.controller.items.forEach((i) => roots.push(i));
        }
        const excluded = new Set(request.exclude ?? []);
        for (const item of roots) {
            if (excluded.has(item)) {
                continue;
            }
            if (!item.parent) {
                plan.set(item, 'all');
            } else {
                const current = plan.get(item.parent);
                if (current !== 'all') {
                    plan.set(item.parent, [...(current ?? []), item]);
                }
            }
        }
        return plan;
    }

    async run(request: vscode.TestRunRequest, token: vscode.CancellationToken): Promise<void> {
        const run = this.controller.createTestRun(request);
        const plan = this.plan(request);
        for (const [file, wanted] of plan) {
            if (token.isCancellationRequested) {
                break;
            }
            const entries: vscode.TestItem[] = [];
            file.children.forEach((c) => entries.push(c));
            const targets = wanted === 'all' ? entries : wanted;
            targets.forEach((t) => run.started(t));
            run.started(file);

            // Run through the last requested entry, so earlier captures are available.
            const lastLine = Math.max(...targets.map((t) => (t.range?.start.line ?? 0) + 1));
            let result: RunResult;
            try {
                const doc = vscode.workspace.textDocuments.find((d) => d.uri.toString() === file.uri!.toString());
                await doc?.save();
                result = await runHurl(this.tool(), file.uri!.fsPath, {
                    toLine: wanted === 'all' ? undefined : lastLine,
                    profile: this.profile(file.uri!.fsPath)
                }, token);
            } catch (e) {
                const msg = new vscode.TestMessage(`Could not start hurl-tools: ${e instanceof Error ? e.message : e}`);
                targets.forEach((t) => run.errored(t, msg));
                run.errored(file, msg);
                continue;
            }
            this.store.record(result);
            // The same request and response log as the Hurl output channel, in Test Results.
            run.appendOutput(formatRun(result, path.basename(file.uri!.fsPath)).replace(/\r?\n/g, '\r\n'), undefined, file);
            this.report(run, file, targets, result);
        }
        run.end();
    }

    private report(run: vscode.TestRun, file: vscode.TestItem, targets: vscode.TestItem[], result: RunResult): void {
        const uri = file.uri!;
        const byLine = new Map<number, HurlEntryResult>();
        for (const f of result.files) {
            for (const e of f.entries) {
                byLine.set(e.line, e);
            }
        }
        let anyFailed = false;
        for (const t of targets) {
            const line1 = (t.range?.start.line ?? 0) + 1;
            const entry = byLine.get(line1);
            if (!entry) {
                // Hurl stopped before this entry: parse error, runtime error upstream, or an
                // earlier failure.
                const msg = new vscode.TestMessage(firstError(result.stderr) ?? 'Entry did not run');
                msg.location = new vscode.Location(uri, new vscode.Position(line1 - 1, 0));
                run.errored(t, msg);
                anyFailed = true;
                continue;
            }
            const failures = entry.asserts.filter((a) => !a.success);
            const duration = entry.time;
            if (failures.length === 0 && entry.calls.length > 0) {
                run.passed(t, duration);
                continue;
            }
            anyFailed = true;
            const messages = failures.map((a) => {
                const m = new vscode.TestMessage(a.message ?? 'Assert failed');
                m.location = new vscode.Location(uri, new vscode.Position(Math.max(a.line - 1, 0), 0));
                return m;
            });
            if (messages.length === 0) {
                const m = new vscode.TestMessage(firstError(result.stderr) ?? 'Request failed');
                m.location = new vscode.Location(uri, new vscode.Position(line1 - 1, 0));
                messages.push(m);
                run.errored(t, messages, duration);
            } else {
                run.failed(t, messages, duration);
            }
        }
        if (anyFailed) {
            run.failed(file, new vscode.TestMessage('One or more entries failed'));
        } else {
            run.passed(file, result.files[0]?.time);
        }
    }

    private async debug(request: vscode.TestRunRequest): Promise<void> {
        const plan = this.plan(request);
        for (const [file] of plan) {
            const folder = vscode.workspace.getWorkspaceFolder(file.uri!);
            await vscode.debug.startDebugging(folder, {
                type: 'hurl',
                request: 'launch',
                name: `Debug ${path.basename(file.uri!.fsPath)}`,
                program: file.uri!.fsPath,
                profile: this.profile(file.uri!.fsPath)
            });
            break; // One debug session at a time.
        }
    }

    dispose(): void {
        this.disposables.forEach((d) => d.dispose());
        this.controller.dispose();
    }
}
