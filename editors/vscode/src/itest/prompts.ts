import * as vscode from 'vscode';

/** One answer to a prompt: an input box's text, a quick pick item's label, a dialog button or folder. */
export type Answer = string | string[] | vscode.Uri[] | undefined;

export interface Shown {
    kind: 'input' | 'quickPick' | 'info' | 'warning' | 'error' | 'openDialog' | 'saveDialog' | 'workspaceFolderPick';
    text: string;
    /** A modal dialog, which waits for an answer. */
    modal?: boolean;
}

/**
 * Replaces VS Code's prompts with scripted answers, so commands that ask questions can
 * run unattended. Each prompt takes the next queued answer; a prompt with none left is
 * cancelled. Every prompt and message shown is recorded.
 */
export class Prompts {
    private queue: Answer[] = [];
    readonly shown: Shown[] = [];
    private readonly saved: Partial<typeof vscode.window> = {};

    install(): void {
        const w = vscode.window as unknown as Record<string, unknown>;
        for (const k of ['showInputBox', 'showQuickPick', 'showInformationMessage', 'showWarningMessage', 'showErrorMessage', 'showOpenDialog', 'showSaveDialog', 'showWorkspaceFolderPick'] as const) {
            (this.saved as Record<string, unknown>)[k] = w[k];
        }
        w.showInputBox = async (o?: vscode.InputBoxOptions) => {
            this.shown.push({ kind: 'input', text: o?.title ?? o?.prompt ?? '' });
            const a = this.next();
            if (typeof a === 'string' && o?.validateInput) {
                const err = await o.validateInput(a);
                if (err) {
                    throw new Error(`input "${a}" for "${o.title}" fails validation: ${typeof err === 'string' ? err : err.message}`);
                }
            }
            return typeof a === 'string' ? a : undefined;
        };
        w.showQuickPick = async (items: readonly (string | vscode.QuickPickItem)[] | Thenable<readonly (string | vscode.QuickPickItem)[]>, o?: vscode.QuickPickOptions) => {
            const list = await items;
            this.shown.push({ kind: 'quickPick', text: o?.title ?? o?.placeHolder ?? '' });
            const a = this.next();
            if (a === undefined) {
                return undefined;
            }
            // An answer names an item by its exact label, part of its label, or its description.
            const find = (want: string) => {
                const hit = list.find((i) => (typeof i === 'string' ? i : i.label) === want)
                    ?? list.find((i) => (typeof i === 'string' ? i : i.label).includes(want))
                    ?? list.find((i) => typeof i !== 'string' && i.description === want);
                if (!hit) {
                    throw new Error(`"${want}" is not among the items of "${o?.title}": ${JSON.stringify(list.map((i) => (typeof i === 'string' ? i : i.label)))}`);
                }
                return hit;
            };
            return Array.isArray(a) ? (a as string[]).map(find) : find(a as string);
        };
        const message = (kind: 'info' | 'warning' | 'error') => async (text: string, ...rest: unknown[]) => {
            const modal = rest.some((r) => typeof r === 'object' && r !== null && (r as vscode.MessageOptions).modal);
            this.shown.push({ kind, text, modal });
            const buttons = rest.filter((r): r is string => typeof r === 'string');
            // Only modal dialogs take queued answers; a notification is left unanswered.
            if (!modal) {
                return undefined;
            }
            const a = this.next();
            if (typeof a === 'string' && !buttons.includes(a)) {
                throw new Error(`"${a}" is not a button of "${text}": ${JSON.stringify(buttons)}`);
            }
            return a;
        };
        w.showInformationMessage = message('info');
        w.showWarningMessage = message('warning');
        w.showErrorMessage = message('error');
        w.showOpenDialog = async (o?: vscode.OpenDialogOptions) => {
            this.shown.push({ kind: 'openDialog', text: o?.openLabel ?? o?.title ?? '' });
            const a = this.next();
            return Array.isArray(a) && a[0] instanceof vscode.Uri ? (a as vscode.Uri[]) : undefined;
        };
        w.showSaveDialog = async (o?: vscode.SaveDialogOptions) => {
            this.shown.push({ kind: 'saveDialog', text: o?.saveLabel ?? o?.title ?? '' });
            const a = this.next();
            return Array.isArray(a) && a[0] instanceof vscode.Uri ? (a[0] as vscode.Uri) : undefined;
        };
        w.showWorkspaceFolderPick = async () => {
            this.shown.push({ kind: 'workspaceFolderPick', text: '' });
            this.next();
            return vscode.workspace.workspaceFolders?.[0];
        };
    }

    uninstall(): void {
        Object.assign(vscode.window, this.saved);
    }

    /** Queues answers for the next prompts, in order. */
    answer(...answers: Answer[]): void {
        this.queue.push(...answers);
    }

    /** Returns and clears what was shown, and how many queued answers were never asked for. */
    drain(): { shown: Shown[]; unused: number } {
        const unused = this.queue.length;
        this.queue = [];
        return { shown: this.shown.splice(0), unused };
    }

    private next(): Answer {
        return this.queue.shift();
    }
}
