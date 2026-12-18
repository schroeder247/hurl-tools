import { execFileSync } from 'child_process';
import * as crypto from 'crypto';
import * as fs from 'fs';
import * as http from 'http';
import * as https from 'https';
import * as os from 'os';
import * as path from 'path';
import * as zlib from 'zlib';

/**
 * A local API with the shapes real services return: JSON lists, XML with a default
 * namespace, HTML, text, bytes, an image, gzip, redirects, cookies, a login, a flaky
 * endpoint (fails twice, then passes), GraphQL, a large body, an echo of whatever was
 * sent, and an OpenAPI description of itself.
 */
export async function startMockApi(): Promise<{ url: string; tlsUrl: string; hits: string[]; close(): void }> {
    let flaky = 0;
    const hits: string[] = [];
    const users = [{ id: 1, name: 'Ada', role: 'admin', tags: ['a', 'b'] }, { id: 2, name: 'Linus', role: 'user', tags: [] as string[] }];
    const handle = (req: http.IncomingMessage, res: http.ServerResponse) => {
  hits.push(`${req.method} ${req.url}`);
  const chunks: Buffer[] = [];
  req.on('data', (c) => chunks.push(c));
  req.on('end', () => {
    const body = Buffer.concat(chunks);
    const u = new URL(req.url ?? "/", `http://${req.headers.host}`);
    const p = u.pathname;
    const json = (code: number, obj: unknown, hdr: Record<string, string | string[]> = {}) => { res.writeHead(code, { 'Content-Type': 'application/json', ...hdr }); res.end(JSON.stringify(obj)); };
    if (p === '/users' && req.method === 'GET') return json(200, { data: users, total: users.length });
    if (p === '/users' && req.method === 'POST') { let b: Record<string, unknown> = {}; try { b = JSON.parse(body.toString()); } catch { return json(400, { error: 'bad json' }); } return json(201, { id: 3, ...b }, { Location: '/users/3' }); }
    let m;
    if ((m = /^\/users\/(\d+)$/.exec(p))) { const x = users.find((y) => y.id === Number(m![1])); return x ? json(200, x) : json(404, { error: 'not found' }); }
    if (p === '/echo' || p.startsWith('/echo/')) return json(200, { method: req.method, query: Object.fromEntries(u.searchParams), queryRaw: u.search, headers: req.headers, contentType: req.headers['content-type'] || null, body: body.toString('utf8'), bodyB64: body.toString('base64'), len: body.length });
    if (p === '/xml') { res.writeHead(200, { 'Content-Type': 'application/xml' }); return res.end('<?xml version="1.0"?><catalog xmlns="urn:books"><book id="b1"><title>Dune</title><price>9.99</price></book><book id="b2"><title>Emma</title><price>5.50</price></book></catalog>'); }
    if (p === '/html') { res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' }); return res.end('<html><head><title>Mock Page</title></head><body><h1 class="t">Hello</h1><a href="/x">x</a></body></html>'); }
    if (p === '/text') { res.writeHead(200, { 'Content-Type': 'text/plain' }); return res.end('line one\nline two\ncafé ✓\n'); }
    if (p === '/bytes') { res.writeHead(200, { 'Content-Type': 'application/octet-stream' }); return res.end(Buffer.from([0, 1, 2, 3, 255, 254])); }
    if (p === '/png') { res.writeHead(200, { 'Content-Type': 'image/png' }); return res.end(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64')); }
    if ((m = /^\/status\/(\d+)$/.exec(p))) return json(Number(m![1]), { status: Number(m![1]) });
    if ((m = /^\/delay\/(\d+)$/.exec(p))) return setTimeout(() => json(200, { waited: Number(m![1]) }), Number(m![1])) as unknown as void;
    if (p === '/login') return json(200, { token: 'tok-' + crypto.randomBytes(3).toString('hex'), user: { id: 7 } }, { 'Set-Cookie': ['sid=s-123; Path=/; HttpOnly', 'theme=light; Path=/'] });
    if (p === '/me') { const c = req.headers.cookie || ''; const a = req.headers.authorization || ''; return /sid=s-123/.test(c) || /^Bearer tok-/.test(a) ? json(200, { id: 7, cookie: c, auth: a }) : json(401, { error: 'unauthorized' }); }
    if (p === '/flaky') { flaky++; return flaky % 3 === 0 ? json(200, { attempt: flaky }) : json(503, { attempt: flaky }); }
    if (p === '/redirect') { res.writeHead(302, { Location: '/users/1' }); return res.end(); }
    if (p === '/hops') { res.writeHead(301, { Location: '/redirect' }); return res.end(); }
    if (p === '/graphql') { let b: unknown = {}; try { b = JSON.parse(body.toString()); } catch { /* not JSON */ } return json(200, { data: { echo: b } }); }
    if (p === '/gzip') { const z = zlib.gzipSync(JSON.stringify({ zipped: true })); res.writeHead(200, { 'Content-Type': 'application/json', 'Content-Encoding': 'gzip' }); return res.end(z); }
    if (p === '/large') return json(200, { items: Array.from({ length: 5000 }, (_, i) => ({ i, name: 'item ' + i, nested: { deep: { v: i * 2 } } })) });
    if (p === '/openapi.json') return json(200, OPENAPI);
    json(404, { error: 'no route ' + p });
  });
};
    const server = http.createServer(handle);
    await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
    const port = (server.address() as { port: number }).port;
    // The same API over HTTPS, with a certificate made for this run (Hurl runs it with `insecure`).
    const tls = https.createServer(selfSignedCertificate(), handle);
    await new Promise<void>((r) => tls.listen(0, '127.0.0.1', r));
    const tlsPort = (tls.address() as { port: number }).port;
    return { url: `http://127.0.0.1:${port}`, tlsUrl: `https://localhost:${tlsPort}`, hits, close: () => { server.close(); tls.close(); } };
}

/** A key and a 90-day certificate for localhost, made with openssl (Git for Windows ships one). */
function selfSignedCertificate(): { key: Buffer; cert: Buffer } {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'hurl-tls-'));
    const key = path.join(dir, 'key.pem');
    const cert = path.join(dir, 'cert.pem');
    const args = ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-keyout', key, '-out', cert, '-days', '90',
        '-subj', '/CN=localhost/O=Hurl Tools Test', '-addext', 'subjectAltName=DNS:localhost,IP:127.0.0.1'];
    const candidates = ['openssl', 'C:\\Program Files\\Git\\usr\\bin\\openssl.exe'];
    for (const bin of candidates) {
        try {
            execFileSync(bin, args, { stdio: 'ignore', env: { ...process.env, MSYS_NO_PATHCONV: '1' } });
            return { key: fs.readFileSync(key), cert: fs.readFileSync(cert) };
        } catch {
            // Try the next one.
        }
    }
    throw new Error('openssl is needed to make the test certificate');
}

const OPENAPI = {
    openapi: '3.0.3',
    info: { title: 'Mock Users', version: '1.0.0' },
    servers: [{ url: 'http://127.0.0.1/' }],
    paths: {
        '/users': {
            get: { operationId: 'listUsers', tags: ['users'], parameters: [{ name: 'limit', in: 'query', schema: { type: 'integer', maximum: 100 } }], responses: { 200: { description: 'ok', content: { 'application/json': { schema: { type: 'object', properties: { data: { type: 'array', items: { $ref: '#/components/schemas/User' } }, total: { type: 'integer' } } } } } } } },
            post: { operationId: 'createUser', tags: ['users'], requestBody: { required: true, content: { 'application/json': { schema: { $ref: '#/components/schemas/NewUser' } } } }, responses: { 201: { description: 'created' } } }
        },
        '/users/{id}': { get: { operationId: 'getUser', tags: ['users'], parameters: [{ name: 'id', in: 'path', required: true, schema: { type: 'integer' } }], responses: { 200: { description: 'ok' } } } }
    },
    components: {
        schemas: {
            User: { type: 'object', properties: { id: { type: 'integer' }, name: { type: 'string' }, role: { type: 'string', enum: ['admin', 'user'] } } },
            NewUser: { type: 'object', required: ['name', 'role'], properties: { name: { type: 'string' }, role: { type: 'string', enum: ['admin', 'user'] }, email: { type: 'string', format: 'email' } } }
        }
    }
};
