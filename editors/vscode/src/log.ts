import * as path from 'path';
import * as vscode from 'vscode';
import { formatRun, summarize } from './logFormat';
import { RunResult } from './run';

/**
 * The "Hurl" output channel: every request and response from Send, Run, Test Explorer
 * and notebooks, so a run always leaves a trace even when nothing else opens.
 */
export class RequestLog implements vscode.Disposable {
    readonly channel = vscode.window.createOutputChannel('Hurl', 'hurl-log');

    append(result: RunResult, label?: string): void {
        const cfg = vscode.workspace.getConfiguration('hurl.log');
        const level = cfg.get<'off' | 'summary' | 'headers' | 'full'>('level', 'full');
        if (level === 'off') {
            return;
        }
        const name = label ?? vscode.workspace.asRelativePath(result.file, true) ?? path.basename(result.file);
        if (level === 'summary') {
            const { requests, failed, time } = summarize(result);
            this.channel.appendLine(`${result.finishedAt.toLocaleTimeString()} ${name}: ${requests} request(s), ${failed} failed, ${time} ms`);
            return;
        }
        this.channel.append(formatRun(result, name, { headers: true, bodies: level === 'full', bodyLines: cfg.get<number>('bodyLines', 20) }));
    }

    show(): void {
        this.channel.show(true);
    }

    dispose(): void {
        this.channel.dispose();
    }
}
