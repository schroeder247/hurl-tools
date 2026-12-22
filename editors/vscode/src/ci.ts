import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { githubWorkflow, gitlabJob, hasGitlabJob, npmScript, workflowFile } from './ciTemplates';
import { readSettings } from './project';
import { edit, readSettingsJson } from './projectEdit';
import { editText, findProjects, readText, writeText } from './sidebar';

/** Makes `hurl-tools run` with no arguments run the project's .hurl files. */
async function ensurePatterns(root: string): Promise<void> {
    const file = path.join(root, '.hurl', 'settings.json');
    const patterns = readSettingsJson(readText(file)).files?.patterns;
    if (!Array.isArray(patterns) || patterns.length === 0) {
        await editText(file, (text) => edit(text, ['files', 'patterns'], ['**/*.hurl']));
    }
}

/** "Hurl: Add CI Workflow…": runs a project's requests as tests in CI or an app's scripts. */
export async function addCi(): Promise<void> {
    const projects = await findProjects();
    if (projects.length === 0) {
        void vscode.window.showInformationMessage('Create a Hurl project first.');
        return;
    }
    const root = projects.length === 1 ? projects[0] : (await vscode.window.showQuickPick(
        projects.map((p) => ({ label: path.basename(p), description: vscode.workspace.asRelativePath(p, true), p })),
        { title: 'Which Hurl project?' }))?.p;
    if (!root) {
        return;
    }
    const repo = vscode.workspace.getWorkspaceFolder(vscode.Uri.file(root))?.uri.fsPath ?? root;
    const dir = path.relative(repo, root).split(path.sep).join('/') || '.';
    const name = path.basename(root);
    const secrets = readSettings(root).requiredSecrets;
    const pkg = findPackageJson(root, repo);

    const choice = await vscode.window.showQuickPick([
        { label: '$(github) GitHub Actions workflow', id: 'github', detail: `.github/workflows/${workflowFile(name)}` },
        { label: '$(gitlab) GitLab CI job', id: 'gitlab', detail: '.gitlab-ci.yml' },
        ...(pkg ? [{ label: '$(package) npm script "test:api"', id: 'npm', detail: vscode.workspace.asRelativePath(pkg, true) }] : [])
    ], { title: `Run ${name}'s requests as tests` });
    if (!choice) {
        return;
    }
    await ensurePatterns(root);

    let target: string;
    if (choice.id === 'github') {
        target = path.join(repo, '.github', 'workflows', workflowFile(name));
        if (fs.existsSync(target) && (await vscode.window.showWarningMessage(`${path.basename(target)} exists. Replace it?`, { modal: true }, 'Replace')) !== 'Replace') {
            return;
        }
        await writeText(target, githubWorkflow(name, dir, secrets, extensionVersion()));
    } else if (choice.id === 'gitlab') {
        target = path.join(repo, '.gitlab-ci.yml');
        if (hasGitlabJob(readText(target), name)) {
            // A second job of the same name would silently replace the first.
            void vscode.window.showInformationMessage(`.gitlab-ci.yml already runs ${name}'s requests.`);
            await vscode.window.showTextDocument(vscode.Uri.file(target));
            return;
        }
        await editText(target, (existing) => `${existing}${existing && !existing.endsWith('\n') ? '\n' : ''}${existing ? '\n' : ''}${gitlabJob(name, dir, secrets, extensionVersion())}`);
    } else {
        target = pkg!;
        const fromPkg = path.relative(path.dirname(target), root).split(path.sep).join('/') || '.';
        await editText(target, (text) => edit(text, ['scripts', 'test:api'], npmScript(fromPkg), 'package.json'));
    }
    await vscode.window.showTextDocument(vscode.Uri.file(target));
    if (secrets.length && choice.id !== 'npm') {
        void vscode.window.showInformationMessage(`Add ${secrets.map((s) => s.toUpperCase()).join(', ')} to your CI secrets: the workflow passes ${secrets.length === 1 ? 'it' : 'them'} as HURL_SECRET_*.`);
    }
}

/** This extension's version, which CI templates pin hurl-tools to. */
function extensionVersion(): string | undefined {
    const v = vscode.extensions.getExtension('schroeder247.hurl')?.packageJSON?.version;
    return typeof v === 'string' && /^\d+\.\d+\.\d+$/.test(v) ? v : undefined;
}

function findPackageJson(from: string, stop: string): string | undefined {
    for (let dir = from; ; dir = path.dirname(dir)) {
        const candidate = path.join(dir, 'package.json');
        if (fs.existsSync(candidate)) {
            return candidate;
        }
        if (dir === stop || path.dirname(dir) === dir) {
            return undefined;
        }
    }
}
