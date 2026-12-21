/** Fits a converted cURL command to the project it lands in. Pure, so it is unit tested. */

export interface ImportContext {
    /** Variables whose value is a base URL (`host=https://api.example.com`), by name. */
    urls: Record<string, string>;
    /** Whether the project's settings follow redirects (`http.location`, on unless set to false). */
    followsRedirects: boolean;
}

const REQUEST = /^(GET|HEAD|POST|PUT|PATCH|DELETE|OPTIONS|CONNECT|TRACE|[A-Z]+)\s+(\S+)\s*$/;

/**
 * hurlfmt's Hurl for a cURL command, made to read like the project's own requests: a URL
 * that starts with a base URL variable's value uses the variable (`{{host}}/users`),
 * `location: true` goes when settings follow redirects anyway, and each request gets a
 * response line (`HTTP 200` for reads, `HTTP *` for writes, which may answer 201 or 204).
 */
export function tidyImportedCurl(hurl: string, ctx: ImportContext): string {
    const bases = Object.entries(ctx.urls)
        .map(([name, value]) => [name, value.trim().replace(/\/+$/, '')] as const)
        .filter(([, value]) => /^https?:\/\/[^/]/.test(value))
        .sort((a, b) => b[1].length - a[1].length);
    const lines = hurl.replace(/\r\n/g, '\n').replace(/\n+$/, '').split('\n');
    const out: string[] = [];
    let inBody = false;
    let method: string | undefined;
    let hasResponse = false;
    const closeRequest = () => {
        if (method && !hasResponse) {
            // After the request's last line, before the blank lines that part requests.
            let at = out.length;
            while (at > 0 && out[at - 1].trim() === '') {
                at--;
            }
            out.splice(at, 0, /^(GET|HEAD|OPTIONS)$/.test(method) ? 'HTTP 200' : 'HTTP *');
        }
        method = undefined;
        hasResponse = false;
    };
    for (let i = 0; i < lines.length; i++) {
        const line = lines[i];
        if (line.trim().startsWith('```')) {
            // A fence opens a body (```json) and a bare one closes it.
            inBody = inBody ? line.trim() !== '```' : true;
            out.push(line);
            continue;
        }
        if (inBody) {
            out.push(line);
            continue;
        }
        if (/^HTTP(\/[\d.]+)?\s/.test(line)) {
            hasResponse = true;
            out.push(line);
            continue;
        }
        const request = REQUEST.exec(line);
        if (request) {
            closeRequest();
            method = request[1];
            let url = request[2];
            for (const [name, value] of bases) {
                if (url === value || url.startsWith(`${value}/`) || url.startsWith(`${value}?`)) {
                    url = `{{${name}}}${url.slice(value.length)}`;
                    break;
                }
            }
            out.push(`${method} ${url}`);
            continue;
        }
        if (line.trim() === '[Options]') {
            const options: string[] = [];
            while (i + 1 < lines.length && /^[a-z][\w.-]*\s*:/.test(lines[i + 1])) {
                options.push(lines[++i]);
            }
            const kept = options.filter((o) => !(ctx.followsRedirects && /^location\s*:\s*true\s*$/.test(o)));
            if (kept.length) {
                out.push(line, ...kept);
            }
            continue;
        }
        out.push(line);
    }
    closeRequest();
    return `${out.join('\n')}\n`;
}
