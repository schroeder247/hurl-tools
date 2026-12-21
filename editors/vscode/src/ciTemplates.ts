/** CI templates that run a Hurl project's requests as tests. Pure, so it is unit tested. */

/**
 * The command that installs hurl-tools in CI. Pinned to `version` (the extension's own, so CI
 * runs what the editor runs, and a new release never changes a build by surprise); with no
 * version, the newest release.
 */
export function installCommand(version?: string): string {
    return version
        ? `curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/v${version}/scripts/install.sh | HURL_TOOLS_VERSION=${version} bash`
        : 'curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash';
}

function secretEnvName(name: string): string {
    return name.toUpperCase().replace(/[^A-Z0-9_]/g, '_');
}

/**
 * The CI name of a project: `api-tests-<project>`, or the project's own name when it already
 * says it holds API tests (`api-tests`, `api_tests`), so no name reads `api-tests-api-tests`.
 */
export function ciName(project: string): string {
    const slug = project.replace(/[^A-Za-z0-9_-]/g, '-');
    return /^api[-_]?tests?(?:$|[-_])/i.test(slug) ? slug : `api-tests-${slug}`;
}

/** The GitHub Actions workflow file for a project, under `.github/workflows/`. */
export function workflowFile(project: string): string {
    return `${ciName(project)}.yml`;
}

/** A GitHub Actions workflow for the project at `dir` (relative to the repo root, `.` for the root). */
export function githubWorkflow(project: string, dir: string, secrets: string[], version?: string): string {
    const env = secrets.length
        ? ['        env:', ...secrets.map((s) => `          HURL_SECRET_${s}: \${{ secrets.${secretEnvName(s)} }}`)]
        : [];
    return [
        `name: API tests (${project})`,
        '',
        'on:',
        '  push:',
        '  pull_request:',
        '',
        'jobs:',
        '  hurl:',
        '    runs-on: ubuntu-latest',
        '    steps:',
        '      - uses: actions/checkout@v4',
        `      - name: Install hurl-tools${version ? ` ${version}` : ''}`,
        `        run: ${installCommand(version)} && echo "$HOME/.local/bin" >> "$GITHUB_PATH"`,
        '      - name: Run the requests as tests',
        `        working-directory: ${dir}`,
        ...env,
        '        run: hurl-tools run',
        ''
    ].join('\n');
}

/** A GitLab CI job for the project at `dir`. */
export function gitlabJob(project: string, dir: string, secrets: string[], version?: string): string {
    return [
        `${ciName(project)}:`,
        '  image: ubuntu:24.04',
        '  before_script:',
        '    - apt-get update && apt-get install -y curl ca-certificates',
        `    - ${installCommand(version)}`,
        '    - export PATH="$HOME/.local/bin:$PATH"',
        ...(secrets.length ? ['  # Define these as masked CI/CD variables:', ...secrets.map((s) => `  #   HURL_SECRET_${s}`)] : []),
        '  script:',
        `    - cd ${dir}`,
        '    - hurl-tools run',
        ''
    ].join('\n');
}

/** The npm script that runs the project's requests from the repo root. */
export function npmScript(dir: string): string {
    return dir === '.' ? 'hurl-tools run' : `cd ${dir} && hurl-tools run`;
}
