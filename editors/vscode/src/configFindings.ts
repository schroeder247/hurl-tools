/** Findings of `hurl-tools check --json`: problems in a project's own `.hurl/` configuration. */
export interface ConfigFinding {
    /** Path relative to the checked root, with `/`. */
    file: string;
    line: number;
    column: number;
    endLine: number;
    endColumn: number;
    severity: 'error' | 'warning' | 'info';
    /** `schema`: found by the file's JSON schema, which VS Code also checks in an open editor. */
    kind: 'schema' | 'check';
    code: string;
    message: string;
    suggestion?: string;
}

export function parseFindings(stdout: string): ConfigFinding[] {
    try {
        const out = JSON.parse(stdout) as { version?: number; findings?: ConfigFinding[] };
        return Array.isArray(out.findings) ? out.findings : [];
    } catch {
        return [];
    }
}

/**
 * Whether to show a finding, given whether its file is open in an editor. VS Code's JSON
 * support checks an open JSON file against the schema itself, so a schema finding would
 * show twice; everything else (missing files, .env lines, unreachable `$schema`) only
 * comes from here.
 */
export function shown(f: ConfigFinding, openAsJson: boolean): boolean {
    // The language server already reports a .hurl file that doesn't parse, as you type.
    if (f.code === 'hurl-syntax') {
        return false;
    }
    // A did-you-mean adds a quick fix VS Code doesn't offer, so it shows either way.
    return !(f.kind === 'schema' && openAsJson && !f.suggestion);
}

/** The text a quick fix puts in place of a finding's range, for a suggested name. */
export function replacement(rangeText: string, suggestion: string): string {
    return rangeText.startsWith('"') ? JSON.stringify(suggestion) : suggestion;
}
