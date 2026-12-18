import * as fs from 'fs';
import * as path from 'path';
import type * as vscode from 'vscode';

/** A program plus the arguments that select one hurl-tools mode. */
export interface ToolCommand {
    command: string;
    args: string[];
    /** Where the binary came from, for the output channel and error messages. */
    source: 'setting' | 'bundled' | 'path' | 'legacy-setting';
}

export type ToolMode = 'lsp' | 'dap' | 'run';

const EXE = process.platform === 'win32' ? '.exe' : '';

/** Legacy per-tool settings, kept so existing setups keep working. */
const LEGACY: Record<ToolMode, { setting: string; binary: string }> = {
    lsp: { setting: 'lsp.path', binary: 'hurl-lsp' },
    dap: { setting: 'dap.path', binary: 'hurl-dap' },
    run: { setting: 'runner.path', binary: 'hurl-runner' }
};

/** Path of the hurl-tools binary shipped inside a platform-specific VSIX. */
export function bundledBinaryPath(extensionPath: string): string {
    return path.join(extensionPath, 'bin', `hurl-tools${EXE}`);
}

/**
 * Resolves how to start a hurl-tools mode, in this order:
 * 1. `hurl.server.path`, an explicit hurl-tools binary.
 * 2. A legacy per-tool setting (`hurl.lsp.path`, `hurl.dap.path`, `hurl.runner.path`).
 * 3. The binary bundled in this extension.
 * 4. `hurl-tools` on PATH.
 */
export function resolveTool(
    mode: ToolMode,
    extensionPath: string,
    config: Pick<vscode.WorkspaceConfiguration, 'get'>,
    exists: (p: string) => boolean = fs.existsSync
): ToolCommand {
    const explicit = config.get<string>('server.path')?.trim();
    if (explicit) {
        return { command: explicit, args: [mode], source: 'setting' };
    }

    const legacy = config.get<string>(LEGACY[mode].setting)?.trim();
    if (legacy && legacy !== LEGACY[mode].binary) {
        return { command: legacy, args: [], source: 'legacy-setting' };
    }

    const bundled = bundledBinaryPath(extensionPath);
    if (exists(bundled)) {
        return { command: bundled, args: [mode], source: 'bundled' };
    }

    return { command: `hurl-tools${EXE}`, args: [mode], source: 'path' };
}

/** A short human description of where a tool came from. */
export function describeSource(tool: ToolCommand): string {
    switch (tool.source) {
        case 'setting':
            return `hurl.server.path (${tool.command})`;
        case 'legacy-setting':
            return `legacy setting (${tool.command})`;
        case 'bundled':
            return 'bundled binary';
        case 'path':
            return 'hurl-tools on PATH';
    }
}

/**
 * The folder to put on the integrated terminal's PATH so that `hurl-tools` there is the
 * binary the extension uses: the bundled one, or the one `hurl.server.path` names. None
 * when the extension itself finds hurl-tools on PATH, or a setting names another program.
 */
export function terminalPathDir(tool: ToolCommand): string | undefined {
    if (tool.source === 'bundled') {
        return path.dirname(tool.command);
    }
    if (tool.source === 'setting' && path.isAbsolute(tool.command) && /^hurl-tools(\.exe)?$/i.test(path.basename(tool.command))) {
        return path.dirname(tool.command);
    }
    return undefined;
}
