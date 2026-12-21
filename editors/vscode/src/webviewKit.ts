/**
 * Shared look for Hurl's webviews (response viewer, request form): VS Code's own theme
 * colors, fonts and codicons, so the pages read as part of the editor in every theme,
 * light, dark and high contrast. No `vscode` import, so the pages render in unit tests.
 */

export const esc = (s: unknown): string =>
    String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&#39;');

export function makeNonce(): string {
    return Math.random().toString(36).slice(2) + Date.now().toString(36);
}

/** A codicon (VS Code's icon font), e.g. `icon('pin')`. */
export function icon(name: string, title?: string): string {
    return `<i class="codicon codicon-${esc(name)}"${title ? ` title="${esc(title)}"` : ''} aria-hidden="true"></i>`;
}

/** Where a page loads its assets from, as the webview gives them. */
export interface WebviewAssets {
    /** `webview.cspSource`. */
    cspSource: string;
    /** URI of `media/codicons/codicon.css`, as `webview.asWebviewUri` gives it. */
    codiconsUri: string;
}

/** The `<head>` every page shares: CSP, codicons, theme CSS, then the page's own CSS. */
export function pageHead(a: WebviewAssets, nonce: string, css: string, title: string, extraCsp = ''): string {
    return `<meta charset="UTF-8"><meta name="viewport" content="width=device-width, initial-scale=1.0">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data: ${a.cspSource}; font-src ${a.cspSource}; style-src 'unsafe-inline' ${a.cspSource}; script-src 'nonce-${nonce}'${extraCsp}">
<title>${esc(title)}</title>
<link rel="stylesheet" href="${esc(a.codiconsUri)}">
<style>${THEME_CSS}${css}</style>`;
}

/** Method colors follow the common API-client convention, from theme chart colors. */
export function methodClass(method: string | undefined): string {
    switch ((method ?? '').toUpperCase()) {
        case 'GET': return 'm-get';
        case 'POST': return 'm-post';
        case 'PUT': return 'm-put';
        case 'PATCH': return 'm-patch';
        case 'DELETE': return 'm-delete';
        default: return 'm-other';
    }
}

/**
 * Building blocks: `.chip` (method), `.pill` (status, counts), `.tabs` (panel-style tabs
 * with count badges), `.seg` (segmented control), `.btn` / `.icon-btn`, `.card`, `.kv`
 * (key-value grid), `.empty` (empty states) and form controls.
 */
export const THEME_CSS = `
:root{--gap:12px;--radius:4px;--mono:var(--vscode-editor-font-family);--muted:var(--vscode-descriptionForeground);
--border:var(--vscode-widget-border,var(--vscode-panel-border));--ok:var(--vscode-testing-iconPassed);--ko:var(--vscode-testing-iconFailed);
--warn:var(--vscode-editorWarning-foreground);--info:var(--vscode-charts-blue)}
*{box-sizing:border-box}
body{font-family:var(--vscode-font-family);font-size:var(--vscode-font-size);color:var(--vscode-foreground);background:var(--vscode-editor-background);margin:0;padding:0 16px 24px;line-height:1.45}
a{color:var(--vscode-textLink-foreground);text-decoration:none;cursor:pointer}a:hover{text-decoration:underline}
code,.mono{font-family:var(--mono);font-size:var(--vscode-editor-font-size)}
.muted{color:var(--muted)}.hidden{display:none!important}.grow{flex:1;min-width:0}
.codicon{font-size:16px;vertical-align:text-bottom}
.chip{font-family:var(--mono);font-weight:700;font-size:11px;letter-spacing:.04em;padding:2px 6px;border-radius:var(--radius);border:1px solid currentColor;line-height:16px;white-space:nowrap}
.m-get{color:var(--vscode-charts-green)}.m-post{color:var(--vscode-charts-yellow)}.m-put{color:var(--vscode-charts-blue)}
.m-patch{color:var(--vscode-charts-purple)}.m-delete{color:var(--vscode-charts-red)}.m-other{color:var(--vscode-charts-foreground,var(--vscode-foreground))}
.pill{display:inline-flex;align-items:center;gap:4px;font-weight:600;font-size:12px;padding:1px 8px;border-radius:10px;white-space:nowrap;line-height:18px}
.pill.ok{background:color-mix(in srgb,var(--ok) 22%,transparent);color:var(--ok)}
.pill.ko{background:color-mix(in srgb,var(--ko) 22%,transparent);color:var(--ko)}
.pill.info{background:color-mix(in srgb,var(--info) 22%,transparent);color:var(--info)}
.pill.warn{background:color-mix(in srgb,var(--warn) 22%,transparent);color:var(--warn)}
.pill.skip{background:color-mix(in srgb,var(--muted) 22%,transparent);color:var(--muted)}
.badge{display:inline-block;min-width:18px;padding:0 5px;border-radius:9px;font-size:11px;line-height:18px;text-align:center;background:var(--vscode-badge-background);color:var(--vscode-badge-foreground);margin-left:6px}
.badge.ko{background:var(--ko);color:var(--vscode-editor-background)}
.btn{display:inline-flex;align-items:center;gap:6px;font:inherit;padding:4px 10px;border-radius:2px;border:1px solid var(--vscode-button-border,transparent);cursor:pointer;
background:var(--vscode-button-secondaryBackground);color:var(--vscode-button-secondaryForeground)}
.btn:hover{background:var(--vscode-button-secondaryHoverBackground)}
.btn.primary{background:var(--vscode-button-background);color:var(--vscode-button-foreground)}.btn.primary:hover{background:var(--vscode-button-hoverBackground)}
.icon-btn{display:inline-flex;align-items:center;justify-content:center;width:26px;height:26px;border:none;border-radius:5px;background:none;color:var(--vscode-icon-foreground,var(--vscode-foreground));cursor:pointer}
.icon-btn:hover{background:var(--vscode-toolbar-hoverBackground)}.icon-btn.on{background:var(--vscode-inputOption-activeBackground);outline:1px solid var(--vscode-inputOption-activeBorder,transparent)}
button:focus-visible,input:focus-visible,select:focus-visible,a:focus-visible,summary:focus-visible{outline:1px solid var(--vscode-focusBorder);outline-offset:-1px}
.tabs{display:flex;gap:4px;border-bottom:1px solid var(--border);overflow-x:auto;scrollbar-width:none}
.tabs button{font:inherit;font-size:11px;text-transform:uppercase;letter-spacing:.04em;background:none;border:none;border-bottom:1px solid transparent;color:var(--vscode-panelTitle-inactiveForeground,var(--muted));padding:8px 8px 6px;cursor:pointer;white-space:nowrap;display:inline-flex;align-items:center}
.tabs button:hover{color:var(--vscode-panelTitle-activeForeground,var(--vscode-foreground))}
.tabs button.on{color:var(--vscode-panelTitle-activeForeground,var(--vscode-foreground));border-bottom-color:var(--vscode-panelTitle-activeBorder,var(--vscode-focusBorder))}
.seg{display:inline-flex;border:1px solid var(--vscode-input-border,var(--border));border-radius:var(--radius);overflow:hidden}
.seg button{font:inherit;font-size:12px;background:none;border:none;color:var(--vscode-foreground);padding:3px 10px;cursor:pointer;opacity:.8}
.seg button+button{border-left:1px solid var(--vscode-input-border,var(--border))}
.seg button.on{opacity:1;background:var(--vscode-inputOption-activeBackground,var(--vscode-button-secondaryBackground));color:var(--vscode-inputOption-activeForeground,var(--vscode-foreground))}
.toolbar{display:flex;align-items:center;gap:8px;padding:10px 0}
.card{border:1px solid var(--border);border-radius:6px;background:var(--vscode-sideBar-background,transparent);margin:12px 0;overflow:hidden}
.card>h3{margin:0;padding:8px 12px;font-size:11px;text-transform:uppercase;letter-spacing:.06em;color:var(--muted);font-weight:600;border-bottom:1px solid var(--border);display:flex;align-items:center;gap:8px}
.kv{display:grid;grid-template-columns:minmax(120px,max-content) 1fr auto;font-size:var(--vscode-font-size)}
.kv>div{padding:5px 12px;border-bottom:1px solid color-mix(in srgb,var(--border) 60%,transparent);min-width:0;overflow-wrap:anywhere}
.kv>.k{color:var(--vscode-symbolIcon-propertyForeground,var(--vscode-foreground));font-family:var(--mono);font-size:var(--vscode-editor-font-size)}
.kv>.v{font-family:var(--mono);font-size:var(--vscode-editor-font-size);white-space:pre-wrap}
.kv>.a{padding:2px 6px;visibility:hidden}.kv>.row-hover,.kv>div:hover+.a,.kv>.a:hover{visibility:visible}
.empty{display:flex;flex-direction:column;align-items:center;gap:6px;padding:32px 12px;color:var(--muted);text-align:center}
.empty .codicon{font-size:28px;opacity:.6}
.banner{display:flex;gap:10px;align-items:flex-start;margin:12px 0 0;padding:8px 12px;border-radius:6px;border:1px solid}
.banner.ko{border-color:color-mix(in srgb,var(--ko) 50%,transparent);background:color-mix(in srgb,var(--ko) 10%,transparent)}
.banner.skip,.banner.info{border-color:var(--border);background:color-mix(in srgb,var(--muted) 8%,transparent)}
.banner.warn{border-color:color-mix(in srgb,var(--warn) 50%,transparent);background:color-mix(in srgb,var(--warn) 10%,transparent)}
.banner .codicon{margin-top:1px}.banner.ko>.codicon{color:var(--ko)}.banner.warn>.codicon{color:var(--warn)}
.banner pre{margin:4px 0 0;font-family:var(--mono);white-space:pre-wrap}
input[type=text],input:not([type]),select{font:inherit;font-family:var(--mono);font-size:var(--vscode-editor-font-size);color:var(--vscode-input-foreground);background:var(--vscode-input-background);
border:1px solid var(--vscode-input-border,transparent);border-radius:2px;padding:4px 6px;width:100%;min-width:0}
select{font-family:var(--vscode-font-family);font-size:var(--vscode-font-size);background:var(--vscode-dropdown-background);color:var(--vscode-dropdown-foreground);border-color:var(--vscode-dropdown-border,transparent)}
input::placeholder{color:var(--vscode-input-placeholderForeground)}
input.invalid{border-color:var(--vscode-inputValidation-errorBorder,var(--ko))}
`;
