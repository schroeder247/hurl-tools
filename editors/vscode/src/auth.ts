import { spawn } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { AuthStatus, describeAuth, freeSecretName, isEndpoint, loopbackOrigin, replaceableSecrets, setAuth } from './authModel';
import { ProfilePicker } from './profiles';
import { readSettingsJson } from './projectEdit';
import { projectRoot, runEnvironment } from './run';
import { ProjectSecrets } from './secrets';
import { ToolCommand } from './server';
import { editText, readText } from './sidebar';
import { ensureTrusted, RESTRICTED_MESSAGE } from './trust';

const CLAIMS_SCHEME = 'hurl-claims';

type Action = 'status' | 'login' | 'refresh' | 'logout' | 'claims';

/** What the Configure Auth wizard has collected: secrets to store, and the names it can't use. */
interface Draft { secrets: Record<string, string>; taken: string[] }

interface Event { event: string; url?: string; redirectUri?: string; userCode?: string; result?: unknown; message?: string }

export class AuthManager implements vscode.Disposable {
    private readonly item = vscode.window.createStatusBarItem('hurl.auth', vscode.StatusBarAlignment.Left, 49);
    private readonly subs: vscode.Disposable[] = [];
    private readonly cache = new Map<string, AuthStatus>();
    private readonly changed = new vscode.EventEmitter<string>();
    /** Decoded claims shown in read-only editors, by URI path. */
    private readonly claimDocs = new Map<string, string>();
    /** Fires with the project root whose auth state changed. */
    readonly onDidChange = this.changed.event;

    constructor(
        private readonly tool: () => ToolCommand,
        private readonly secrets: ProjectSecrets,
        private readonly profiles: ProfilePicker,
        private readonly output: vscode.OutputChannel
    ) {
        this.item.name = 'Hurl Auth';
        const watcher = vscode.workspace.createFileSystemWatcher('**/.hurl/{settings.json,cache/auth/*.json}');
        const reset = () => {
            this.cache.clear();
            void this.update();
            this.changed.fire('');
        };
        this.subs.push(
            watcher, watcher.onDidChange(reset), watcher.onDidCreate(reset), watcher.onDidDelete(reset),
            profiles.onDidChange(reset),
            secrets.onDidChange(reset),
            vscode.workspace.onDidGrantWorkspaceTrust(reset),
            vscode.window.onDidChangeActiveTextEditor(() => void this.update()),
            vscode.workspace.registerTextDocumentContentProvider(CLAIMS_SCHEME, { provideTextDocumentContent: (u) => this.claimDocs.get(u.path) ?? '' }),
            vscode.commands.registerCommand('hurl.auth.signIn', (arg?: unknown) => this.signIn(this.rootOf(arg))),
            vscode.commands.registerCommand('hurl.auth.refresh', (arg?: unknown) => this.refresh(this.rootOf(arg))),
            vscode.commands.registerCommand('hurl.auth.signOut', (arg?: unknown) => this.signOut(this.rootOf(arg))),
            vscode.commands.registerCommand('hurl.auth.showClaims', (arg?: unknown) => this.showClaims(this.rootOf(arg))),
            vscode.commands.registerCommand('hurl.auth.configure', (arg?: unknown) => this.configure(this.rootOf(arg)))
        );
        void this.update();
    }

    /** The project a command acts on: its argument (a root, file URI or sidebar node), else the active file's. */
    private rootOf(arg: unknown): string | undefined {
        if (typeof arg === 'string') {
            return arg;
        }
        if (arg instanceof vscode.Uri) {
            return projectRoot(arg.fsPath);
        }
        if (arg && typeof arg === 'object' && 'root' in arg && typeof (arg as { root: unknown }).root === 'string') {
            return (arg as { root: string }).root;
        }
        const doc = vscode.window.activeTextEditor?.document.uri;
        if (doc?.scheme === 'file') {
            return projectRoot(doc.fsPath);
        }
        return vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    }

    /** Runs `hurl-tools auth <action> --json` for `root`; `onEvent` sees each sign-in step. */
    private async exec(root: string, action: Action, onEvent?: (e: Event) => void, token?: vscode.CancellationToken): Promise<unknown> {
        if (!(await ensureTrusted())) {
            throw new Error(RESTRICTED_MESSAGE);
        }
        const t = this.tool();
        if (t.source === 'legacy-setting') {
            throw new Error('Auth needs the hurl-tools binary: clear the "hurl.runner.path" setting.');
        }
        const args = [...t.args.slice(0, -1), 'auth', action, '--json', '--root', root];
        const profile = this.profiles.forRoot(root);
        if (profile) {
            args.push('--profile', profile);
        }
        const env = await runEnvironment(root);
        return new Promise((resolve, reject) => {
            const child = spawn(t.command, args, { cwd: root, env });
            let buf = '';
            let result: unknown;
            let error: string | undefined;
            let stderr = '';
            const sub = token?.onCancellationRequested(() => child.kill());
            child.stdout.on('data', (d: Buffer) => {
                buf += d.toString('utf8');
                let nl: number;
                while ((nl = buf.indexOf('\n')) >= 0) {
                    const line = buf.slice(0, nl).trim();
                    buf = buf.slice(nl + 1);
                    if (!line) {
                        continue;
                    }
                    try {
                        const e = JSON.parse(line) as Event;
                        if (e.event === 'result') {
                            result = e.result;
                        } else if (e.event === 'error') {
                            error = e.message;
                        } else {
                            onEvent?.(e);
                        }
                    } catch {
                        // Not ours.
                    }
                }
            });
            child.stderr.on('data', (d: Buffer) => {
                stderr += d.toString('utf8');
            });
            child.on('error', (e) => {
                sub?.dispose();
                reject(e);
            });
            child.on('close', (code) => {
                sub?.dispose();
                if (token?.isCancellationRequested) {
                    reject(new vscode.CancellationError());
                } else if (error || code !== 0) {
                    reject(new Error(error ?? (stderr.trim() || `hurl-tools auth ${action} exited with ${code}`)));
                } else {
                    resolve(result);
                }
            });
        });
    }

    private key(root: string): string {
        return `${root}\u0000${this.profiles.forRoot(root) ?? ''}`;
    }

    /** The auth state of the project at `root` (cached until settings, tokens or the profile change). */
    async status(root: string): Promise<AuthStatus> {
        if (!vscode.workspace.isTrusted) {
            // Checking runs hurl-tools, which Restricted Mode forbids. Say nothing (a fresh
            // clone opens untrusted) and check once the folder is trusted.
            return { method: 'none', state: 'none' };
        }
        const k = this.key(root);
        const hit = this.cache.get(k);
        if (hit) {
            return hit;
        }
        let s: AuthStatus;
        if (!this.hasAuth(root)) {
            s = { method: 'none', state: 'none' };
        } else {
            try {
                s = ((await this.exec(root, 'status')) as AuthStatus) ?? { method: 'none', state: 'none' };
            } catch (e) {
                s = { method: 'unknown', state: 'error', error: e instanceof Error ? e.message : String(e) };
            }
        }
        this.cache.set(k, s);
        return s;
    }

    /** Whether any level's settings (or a profile) of `root` mention auth: no process for projects without it. */
    hasAuth(root: string): boolean {
        let dir = root;
        for (;;) {
            try {
                if (/"auth"\s*:/.test(fs.readFileSync(path.join(dir, '.hurl', 'settings.json'), 'utf8'))) {
                    return true;
                }
            } catch {
                // No settings at this level.
            }
            const up = path.dirname(dir);
            if (up === dir || fs.existsSync(path.join(dir, '.git'))) {
                return false;
            }
            dir = up;
        }
    }

    private async update(): Promise<void> {
        const doc = vscode.window.activeTextEditor?.document;
        if (doc?.languageId !== 'hurl' || doc.uri.scheme !== 'file') {
            this.item.hide();
            return;
        }
        const root = projectRoot(doc.uri.fsPath);
        const s = await this.status(root);
        if (s.method === 'none') {
            this.item.hide();
            return;
        }
        const d = describeAuth(s);
        this.item.text = d.text;
        this.item.tooltip = d.tooltip;
        this.item.backgroundColor = d.warning ? new vscode.ThemeColor('statusBarItem.warningBackground') : undefined;
        this.item.command = s.method === 'oauth2' && (s.state === 'signedOut' || s.state === 'expired')
            ? { command: 'hurl.auth.signIn', title: 'Sign In', arguments: [root] }
            : { command: 'hurl.auth.showClaims', title: 'Show Token Claims', arguments: [root] };
        this.item.show();
    }

    private forget(root: string): void {
        this.cache.delete(this.key(root));
        void this.update();
        this.changed.fire(root);
    }

    private async needsAuth(root: string | undefined): Promise<string | undefined> {
        if (!root) {
            void vscode.window.showWarningMessage('Open a .hurl file of a project first.');
            return undefined;
        }
        if (!this.hasAuth(root)) {
            const pick = await vscode.window.showInformationMessage(`${path.basename(root)} has no auth in .hurl/settings.json.`, 'Configure Auth…');
            if (pick) {
                await this.configure(root);
            }
            return undefined;
        }
        return root;
    }

    /** Signs in (browser or device code for those flows) and caches the token. */
    async signIn(root: string | undefined, action: Action = 'login'): Promise<void> {
        root = await this.needsAuth(root);
        if (!root) {
            return;
        }
        const project = path.basename(root);
        try {
            const result = await vscode.window.withProgress(
                { location: vscode.ProgressLocation.Notification, title: `Hurl: signing in for ${project}`, cancellable: true },
                (progress, token) => this.exec(root!, action, (e) => {
                    if (e.event === 'open' && e.url && /^https?:/i.test(e.url)) {
                        progress.report({ message: 'continue in your browser…' });
                        void this.openSignIn(e.url, e.redirectUri);
                    } else if (e.event === 'device' && e.userCode) {
                        // One notification: the code is on the clipboard and the page opens.
                        progress.report({ message: `paste the code ${e.userCode} (copied) on the page that opened: ${e.url}` });
                        void vscode.env.clipboard.writeText(e.userCode);
                        if (e.url && /^https?:/i.test(e.url)) {
                            void vscode.env.openExternal(vscode.Uri.parse(e.url, true));
                        }
                    }
                }, token)
            ) as AuthStatus;
            this.forget(root);
            const d = describeAuth(result);
            vscode.window.setStatusBarMessage(`Hurl auth for ${project}: ${d.tooltip.split('\n')[0]}`, 5000);
        } catch (e) {
            if (e instanceof vscode.CancellationError) {
                return;
            }
            const msg = e instanceof Error ? e.message : String(e);
            this.output.appendLine(`Auth (${project}): ${msg}`);
            void vscode.window.showErrorMessage(`Hurl sign-in failed: ${msg}`);
        }
    }

    /**
     * Opens the sign-in page. The browser runs where VS Code's window is, but hurl-tools
     * waits for the redirect on 127.0.0.1 of the machine it runs on. Over Remote SSH, WSL
     * or a container those differ, so forward the redirect's port to this machine first.
     */
    private async openSignIn(url: string, redirectUri: string | undefined): Promise<void> {
        const origin = redirectUri ? loopbackOrigin(redirectUri) : undefined;
        const loopback = origin ? vscode.Uri.parse(origin, true) : undefined;
        if (vscode.env.remoteName && loopback) {
            try {
                const local = await vscode.env.asExternalUri(loopback);
                if (local.authority !== loopback.authority) {
                    // Forwarded to another port (or a tunnel URL): the identity provider would
                    // still redirect to the first one, so the sign-in could never finish.
                    void vscode.window.showWarningMessage(
                        `Hurl sign-in waits on ${loopback.authority} on the remote machine, which this window reaches only as ${local.authority}. ` +
                        'Set "redirectPort" in the auth settings to a free port, or use the device code flow ("flow": "deviceCode").'
                    );
                }
            } catch (err) {
                this.output.appendLine(`Auth: could not forward ${loopback.toString()}: ${err instanceof Error ? err.message : String(err)}`);
            }
        }
        await vscode.env.openExternal(vscode.Uri.parse(url, true));
    }

    async refresh(root: string | undefined): Promise<void> {
        await this.signIn(root, 'refresh');
    }

    async signOut(root: string | undefined): Promise<void> {
        root = await this.needsAuth(root);
        if (!root) {
            return;
        }
        try {
            const r = (await this.exec(root, 'logout')) as { cleared?: boolean };
            this.forget(root);
            vscode.window.setStatusBarMessage(r?.cleared ? `Hurl: signed out of ${path.basename(root)}` : 'Hurl: no token to clear', 4000);
        } catch (e) {
            void vscode.window.showErrorMessage(`Hurl: ${e instanceof Error ? e.message : String(e)}`);
        }
    }

    /** Opens the token's decoded JWT header and claims (never the token) in a read-only editor. */
    async showClaims(root: string | undefined): Promise<void> {
        root = await this.needsAuth(root);
        if (!root) {
            return;
        }
        try {
            const r = (await this.exec(root, 'claims')) as { opaque?: boolean; header?: unknown; claims?: Record<string, unknown> };
            if (r?.opaque) {
                void vscode.window.showInformationMessage('The token is not a JWT: it has no claims to show.');
                return;
            }
            const exp = typeof r?.claims?.exp === 'number' ? `// expires ${new Date((r.claims.exp as number) * 1000).toLocaleString()}\n` : '';
            // A read-only document: nothing to save, and it can't be mistaken for a file.
            const docPath = `/${path.basename(root)} token claims.jsonc`;
            this.claimDocs.set(docPath, `// Token claims for ${path.basename(root)} (decoded, signature not checked)\n${exp}${JSON.stringify(r, null, 2)}\n`);
            const uri = vscode.Uri.from({ scheme: CLAIMS_SCHEME, path: docPath, query: String(Date.now()) });
            const doc = await vscode.workspace.openTextDocument(uri);
            await vscode.languages.setTextDocumentLanguage(doc, 'jsonc');
            await vscode.window.showTextDocument(doc, { preview: true });
        } catch (e) {
            const msg = e instanceof Error ? e.message : String(e);
            if (/not signed in/.test(msg)) {
                const pick = await vscode.window.showInformationMessage(`Not signed in for ${path.basename(root)}.`, 'Sign In');
                if (pick) {
                    await this.signIn(root);
                }
                return;
            }
            void vscode.window.showErrorMessage(`Hurl: ${msg}`);
        }
    }

    /**
     * Asks for a value to keep in the keychain; returns its `{ "secret": name }`, or undefined if
     * cancelled. The value waits in `draft` until the wizard is done, so leaving it halfway
     * changes nothing.
     */
    private async secret(draft: Draft, base: string, title: string): Promise<{ secret: string } | undefined> {
        const value = await vscode.window.showInputBox({ title, prompt: 'Kept in your OS keychain, never in the repo (CI: set HURL_SECRET_<name>).', password: true, ignoreFocusOut: true });
        if (value === undefined) {
            return undefined;
        }
        const name = freeSecretName(base, [...draft.taken, ...Object.keys(draft.secrets)]);
        draft.secrets[name] = value;
        return { secret: name };
    }

    private async ask(title: string, value = '', prompt?: string): Promise<string | undefined> {
        return vscode.window.showInputBox({ title, value, prompt, ignoreFocusOut: true });
    }

    private async askUrl(title: string, prompt?: string): Promise<string | undefined> {
        const url = await vscode.window.showInputBox({
            title, value: 'https://', prompt, ignoreFocusOut: true,
            validateInput: (v) => (isEndpoint(v) ? undefined : 'Enter a full URL, such as https://login.example.com/token, or one that starts with a {{variable}}')
        });
        return url?.trim();
    }

    /** A quick-pick wizard: method, its settings, credentials to the keychain; writes "auth" to settings.json. */
    async configure(root: string | undefined): Promise<void> {
        if (!root || !fs.existsSync(path.join(root, '.hurl'))) {
            void vscode.window.showWarningMessage('Open a .hurl file of a Hurl project (a folder with .hurl/) first.');
            return;
        }
        type Pick = vscode.QuickPickItem & { method: string };
        const methods: Pick[] = [
            { label: 'OAuth 2', method: 'oauth2', description: 'client credentials, authorization code (PKCE), device code, password' },
            { label: 'Bearer token', method: 'bearer', description: 'Authorization: Bearer <token>' },
            { label: 'API key', method: 'apiKey', description: 'a header or query parameter' },
            { label: 'Basic', method: 'basic', description: 'user name and password' },
            { label: 'JWT', method: 'jwt', description: 'signed for each run (HS256, RS256…)' },
            { label: 'AWS SigV4', method: 'awsSigv4', description: 'signed with AWS keys' },
            { label: 'Digest', method: 'digest', description: 'HTTP Digest' },
            { label: 'NTLM', method: 'ntlm', description: 'Windows NTLM' },
            { label: 'Client certificate', method: 'mtls', description: 'mTLS with a certificate and key' },
            { label: 'None', method: 'none', description: 'remove auth from this project' }
        ];
        const method = await vscode.window.showQuickPick(methods, { title: `Hurl auth · ${path.basename(root)}`, placeHolder: 'How does this API authenticate?' });
        if (!method) {
            return;
        }
        const file = path.join(root, '.hurl', 'settings.json');
        const text = readText(file);
        const profiles = Object.keys(readSettingsJson(text).profiles ?? {});
        let profile: string | undefined;
        if (profiles.length) {
            const where = await vscode.window.showQuickPick(
                [{ label: 'Every profile', value: undefined as string | undefined, description: 'the project\'s "auth"' }, ...profiles.map((p) => ({ label: p, value: p as string | undefined, description: `only profile ${p}` }))],
                { title: 'Where should it apply?' }
            );
            if (!where) {
                return;
            }
            profile = where.value;
        }
        const replaced = replaceableSecrets(text, profile);
        const draft: Draft = { secrets: {}, taken: Object.keys(await this.secrets.own(root)).filter((n) => !replaced.includes(n)) };
        const auth = await this.build(draft, method.method);
        if (auth === undefined) {
            return;
        }
        // The file as it is now: it may have changed while the questions were open.
        await editText(file, (now) => setAuth(now, auth, profile));
        for (const [name, value] of Object.entries(draft.secrets)) {
            await this.secrets.store(root, name, value);
        }
        this.forget(root);
        const interactive = method.method === 'oauth2' && ['authorizationCode', 'deviceCode'].includes((auth as { flow?: string }).flow ?? '');
        if (interactive) {
            const pick = await vscode.window.showInformationMessage(`Auth set for ${path.basename(root)}. Sign in now?`, 'Sign In');
            if (pick) {
                await this.signIn(root);
            }
        } else {
            vscode.window.setStatusBarMessage(`Hurl: ${method.label} auth set for ${path.basename(root)}`, 4000);
        }
    }

    /** The "auth" block for `method`, asking for what it needs. Undefined if cancelled. */
    private async build(draft: Draft, method: string): Promise<unknown> {
        switch (method) {
            case 'none':
                return 'none';
            case 'bearer': {
                const token = await this.secret(draft, 'auth_token', 'Bearer token');
                return token && { method, token };
            }
            case 'apiKey': {
                const where = await vscode.window.showQuickPick(['header', 'query'], { title: 'Send the key in' });
                if (!where) {
                    return undefined;
                }
                const name = await this.ask(where === 'header' ? 'Header name' : 'Query parameter name', where === 'header' ? 'X-API-Key' : 'api_key');
                if (!name) {
                    return undefined;
                }
                const value = await this.secret(draft, 'api_key', 'API key');
                return value && { method, in: where, name, value };
            }
            case 'basic':
            case 'digest':
            case 'ntlm': {
                const username = await this.ask('User name', '', 'Plain text or {{variable}}');
                if (username === undefined) {
                    return undefined;
                }
                const password = await this.secret(draft, 'auth_password', 'Password');
                return password && { method, username, password };
            }
            case 'jwt': {
                const algorithm = await vscode.window.showQuickPick(['HS256', 'HS384', 'HS512', 'RS256', 'RS384', 'RS512'], { title: 'Signing algorithm' });
                if (!algorithm) {
                    return undefined;
                }
                const secret = await this.secret(draft, 'jwt_key', algorithm.startsWith('HS') ? 'HMAC secret' : 'RSA private key (PEM text)');
                if (!secret) {
                    return undefined;
                }
                const sub = await this.ask('Subject claim (sub)', '', 'Optional; add more under "claims" in settings.json');
                if (sub === undefined) {
                    return undefined;
                }
                return { method, algorithm, secret, claims: sub ? { sub } : {}, expiresIn: 300 };
            }
            case 'awsSigv4': {
                const region = await this.ask('AWS region', process.env.AWS_REGION ?? 'us-east-1');
                if (!region) {
                    return undefined;
                }
                const service = await this.ask('AWS service', 'execute-api');
                if (!service) {
                    return undefined;
                }
                const keys = await vscode.window.showQuickPick(
                    [{ label: 'From the AWS environment', description: 'AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_SESSION_TOKEN' }, { label: 'Store keys in the keychain' }],
                    { title: 'AWS keys' }
                );
                if (!keys) {
                    return undefined;
                }
                if (keys.label.startsWith('From')) {
                    return { method, region, service };
                }
                const accessKeyId = await this.secret(draft, 'aws_access_key_id', 'AWS access key ID');
                const secretAccessKey = accessKeyId && (await this.secret(draft, 'aws_secret_access_key', 'AWS secret access key'));
                return secretAccessKey && { method, region, service, accessKeyId, secretAccessKey };
            }
            case 'mtls': {
                const cert = await this.ask('Client certificate (PEM file path)', '', 'Relative to the project, or absolute');
                if (!cert) {
                    return undefined;
                }
                const key = await this.ask('Private key (PEM file path)', '', 'Leave empty if the certificate file holds the key');
                if (key === undefined) {
                    return undefined;
                }
                return { method, certificate: key ? { cert, key } : { cert } };
            }
            case 'oauth2': {
                type Flow = vscode.QuickPickItem & { flow: string };
                const flow = await vscode.window.showQuickPick<Flow>([
                    { label: 'Client credentials', flow: 'clientCredentials', description: 'service to service; no sign-in' },
                    { label: 'Authorization code + PKCE', flow: 'authorizationCode', description: 'sign in in the browser' },
                    { label: 'Device code', flow: 'deviceCode', description: 'enter a code on another device' },
                    { label: 'Password', flow: 'password', description: 'user name and password (legacy)' }
                ], { title: 'OAuth 2 flow' });
                if (!flow) {
                    return undefined;
                }
                const out: Record<string, unknown> = { method, flow: flow.flow };
                if (flow.flow === 'authorizationCode') {
                    const u = await this.askUrl('Authorization URL', 'Where the browser signs in, e.g. https://login.example.com/oauth2/authorize');
                    if (!u) {
                        return undefined;
                    }
                    out.authorizationUrl = u;
                }
                if (flow.flow === 'deviceCode') {
                    const u = await this.askUrl('Device authorization URL');
                    if (!u) {
                        return undefined;
                    }
                    out.deviceAuthorizationUrl = u;
                }
                const tokenUrl = await this.askUrl('Token URL', 'e.g. https://login.example.com/oauth2/token');
                if (!tokenUrl) {
                    return undefined;
                }
                out.tokenUrl = tokenUrl;
                const clientId = await this.ask('Client ID', '', 'Plain text or {{variable}}');
                if (!clientId) {
                    return undefined;
                }
                out.clientId = clientId;
                const client = flow.flow === 'clientCredentials' ? 'Has a client secret'
                    : await vscode.window.showQuickPick(['No client secret (public client)', 'Has a client secret'], { title: 'Client secret' });
                if (!client) {
                    return undefined;
                }
                if (client.startsWith('Has')) {
                    const s = await this.secret(draft, 'client_secret', 'Client secret');
                    if (!s) {
                        return undefined;
                    }
                    out.clientSecret = s;
                }
                if (flow.flow === 'password') {
                    const username = await this.ask('User name', '', 'Plain text or {{variable}}');
                    if (username === undefined) {
                        return undefined;
                    }
                    out.username = username;
                    const password = await this.secret(draft, 'auth_password', 'Password');
                    if (!password) {
                        return undefined;
                    }
                    out.password = password;
                }
                const scopes = await this.ask('Scopes', '', 'Separated by spaces; empty for none');
                if (scopes === undefined) {
                    return undefined;
                }
                out.scopes = scopes.split(/\s+/).filter(Boolean);
                return out;
            }
        }
        return undefined;
    }

    dispose(): void {
        this.changed.dispose();
        this.item.dispose();
        this.subs.forEach((s) => s.dispose());
    }
}

