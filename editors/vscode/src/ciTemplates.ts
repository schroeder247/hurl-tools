/** CI templates that run a Hurl project's requests as tests. Pure, so it is unit tested. */

const INSTALL = 'curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash';

function secretEnvName(name: string): string {
    return name.toUpperCase().replace(/[^A-Z0-9_]/g, '_');
}

/** A GitHub Actions workflow for the project at `dir` (relative to the repo root, `.` for the root). */
export function githubWorkflow(project: string, dir: string, secrets: string[]): string {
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
        '      - name: Install hurl-tools',
        `        run: ${INSTALL} && echo "$HOME/.local/bin" >> "$GITHUB_PATH"`,
        '      - name: Run the requests as tests',
        `        working-directory: ${dir}`,
        ...env,
        '        run: hurl-tools run',
        ''
    ].join('\n');
}

/** A GitLab CI job for the project at `dir`. */
export function gitlabJob(project: string, dir: string, secrets: string[]): string {
    return [
        `api-tests-${project.replace(/[^A-Za-z0-9_-]/g, '-')}:`,
        '  image: ubuntu:24.04',
        '  before_script:',
        '    - apt-get update && apt-get install -y curl ca-certificates',
        `    - ${INSTALL}`,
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
