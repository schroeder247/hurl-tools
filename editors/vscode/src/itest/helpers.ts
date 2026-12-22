import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as http from 'http';
import * as path from 'path';

/** A local HTTP server that records each request path and echoes `/echo/<text>`. */
export interface EchoServer {
    url: string;
    hits: string[];
    close(): void;
}

export async function startEchoServer(): Promise<EchoServer> {
    const hits: string[] = [];
    const server = http.createServer((req, res) => {
        hits.push(req.url ?? '');
        const echo = /^\/echo\/(.*)$/.exec(req.url ?? '');
        res.end(echo ? decodeURIComponent(echo[1]) : 'hi');
    });
    await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
    const port = (server.address() as { port: number }).port;
    return { url: `http://127.0.0.1:${port}`, hits, close: () => server.close() };
}

/** Polls `check` until it returns a value that is not undefined, or fails after `ms`. */
export async function eventually<T>(what: string, check: () => T | undefined, ms = 30000): Promise<T> {
    const deadline = Date.now() + ms;
    for (;;) {
        const value = check();
        if (value !== undefined) {
            return value;
        }
        if (Date.now() > deadline) {
            throw new Error(`timed out waiting for ${what}`);
        }
        await new Promise((r) => setTimeout(r, 200));
    }
}

/** Resolves with `p`'s value, or with `fallback` if it takes longer than `ms`. */
export function within<T>(p: PromiseLike<T>, ms: number, fallback: T): Promise<T> {
    return Promise.race([Promise.resolve(p), new Promise<T>((r) => setTimeout(() => r(fallback), ms))]);
}

/** Like `eventually`, for a check that awaits. */
export async function eventuallyAsync<T>(what: string, check: () => Promise<T | undefined>, ms = 30000): Promise<T> {
    const deadline = Date.now() + ms;
    for (;;) {
        const value = await check();
        if (value !== undefined) {
            return value;
        }
        if (Date.now() > deadline) {
            throw new Error(`timed out waiting for ${what}`);
        }
        await new Promise((r) => setTimeout(r, 500));
    }
}

/** Saves a screenshot when HURL_ITEST_SHOTS names a folder. */
export function shot(name: string): void {
    const dir = process.env.HURL_ITEST_SHOTS;
    if (dir) {
        fs.mkdirSync(dir, { recursive: true });
        execFileSync('import', ['-window', 'root', path.join(dir, `${name}.png`)]);
    }
}
