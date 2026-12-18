/**
 * Pure helpers over a response body: how to show it and how to save it. No `vscode`
 * import, so these are unit-tested with plain mocha.
 */

interface Header { name: string; value: string }
interface BodyResult {
    calls: { response: { headers: Header[]; bodyText?: string; bodyBase64?: string } }[];
}

/** How the response viewer shows a body. */
export type BodyKind = 'json' | 'xml' | 'html' | 'text' | 'image' | 'binary';

/** The kind of a body from its Content-Type and, when that says little, its first bytes. */
export function bodyKind(contentType: string, text: string | undefined): BodyKind {
    const t = contentType.toLowerCase().split(';')[0].trim();
    if (text === undefined) {
        return t.startsWith('image/') ? 'image' : 'binary';
    }
    if (t.includes('json')) {
        return 'json';
    }
    if (t.includes('html')) {
        return 'html';
    }
    // application/xml, text/xml, application/soap+xml, application/atom+xml, image/svg+xml...
    if (t.endsWith('/xml') || t.endsWith('+xml')) {
        return 'xml';
    }
    if (!t || t === 'text/plain' || t === 'application/octet-stream') {
        const head = text.trimStart();
        if (/^[[{]/.test(head)) {
            return 'json';
        }
        if (/^<!doctype html|^<html[\s>]/i.test(head)) {
            return 'html';
        }
        if (head.startsWith('<?xml') || /^<[A-Za-z_][\w.:-]*[\s/>]/.test(head)) {
            return 'xml';
        }
    }
    return 'text';
}

/** The last call's response body as bytes, or undefined when there is none. */
export function responseBytes(result: BodyResult): Uint8Array | undefined {
    const res = result.calls.at(-1)?.response;
    if (res?.bodyBase64 !== undefined) {
        return Buffer.from(res.bodyBase64, 'base64');
    }
    if (res?.bodyText) {
        return Buffer.from(res.bodyText, 'utf8');
    }
    return undefined;
}

const EXTENSIONS: Record<string, string> = {
    'application/json': 'json', 'application/xml': 'xml', 'text/xml': 'xml', 'text/html': 'html',
    'text/plain': 'txt', 'text/csv': 'csv', 'application/pdf': 'pdf', 'application/zip': 'zip',
    'application/gzip': 'gz', 'image/png': 'png', 'image/jpeg': 'jpg', 'image/gif': 'gif',
    'image/webp': 'webp', 'image/svg+xml': 'svg', 'application/yaml': 'yaml', 'text/yaml': 'yaml',
    'application/javascript': 'js', 'text/css': 'css', 'application/octet-stream': 'bin'
};

/**
 * A file name for saving a body: the server's Content-Disposition filename when it gives
 * one, else `response.<ext>` from the Content-Type.
 */
export function bodyFileName(headers: Header[]): string {
    const get = (n: string) => headers.find((h) => h.name.toLowerCase() === n)?.value ?? '';
    const disposition = get('content-disposition');
    const star = /filename\*\s*=\s*(?:UTF-8|utf-8)?''([^;]+)/.exec(disposition);
    const plain = /filename\s*=\s*"?([^";]+)"?/.exec(disposition);
    let name = '';
    try {
        name = star ? decodeURIComponent(star[1].trim()) : plain?.[1].trim() ?? '';
    } catch {
        name = plain?.[1].trim() ?? '';
    }
    // Never let a server pick a folder.
    name = name.split(/[\\/]/).pop()!.replace(/^\.+/, '');
    if (name) {
        return name;
    }
    const type = get('content-type').toLowerCase().split(';')[0].trim();
    const ext = EXTENSIONS[type] ?? (type.endsWith('+json') ? 'json' : type.endsWith('+xml') ? 'xml' : type.startsWith('text/') ? 'txt' : 'bin');
    return `response.${ext}`;
}

export function formatBytes(n: number): string {
    if (n < 1024) {
        return `${n} bytes`;
    }
    return n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KB` : `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

/** A classic hex dump (offset, 16 bytes in hex, ASCII) of at most `limit` bytes. */
export function hexDump(bytes: Uint8Array, limit = 4096): string {
    const lines: string[] = [];
    const end = Math.min(bytes.length, limit);
    for (let off = 0; off < end; off += 16) {
        const row = Array.from(bytes.subarray(off, Math.min(off + 16, end)));
        const hex = row.map((b) => b.toString(16).padStart(2, '0')).join(' ');
        const ascii = row.map((b) => (b >= 0x20 && b < 0x7f ? String.fromCharCode(b) : '.')).join('');
        lines.push(`${off.toString(16).padStart(8, '0')}  ${hex.padEnd(47)}  ${ascii}`);
    }
    return lines.join('\n');
}

/**
 * Webview script: builds the XML/HTML tree from the raw markup with the webview's
 * DOMParser. Every element, attribute and text value carries its XPath in
 * `data-vscode-context`, for the Add Assert / Capture / Copy XPath menu. Paths follow
 * Hurl's rules: the default namespace is the `_` prefix, HTML has no namespaces.
 */
export const XML_TREE_SCRIPT = `
(() => {
  const host = document.querySelector('.tree.xml');
  const src = document.getElementById('markup');
  if (!host || !src) return;
  const html = host.dataset.kind === 'html';
  const doc = new DOMParser().parseFromString(src.textContent, html ? 'text/html' : 'application/xml');
  const showRaw = (why) => {
    host.textContent = why;
    host.classList.add('muted');
  };
  if (!html && doc.getElementsByTagName('parsererror').length) return showRaw('Not well-formed XML: see Raw.');
  const MAX = 5000;
  let count = 0;
  // Hurl registers every prefix, and the first default namespace as \`_\`; others need local-name().
  let firstDefault = null;
  for (const el of html ? [] : Array.from(doc.getElementsByTagName('*'))) {
    if (!el.prefix && el.namespaceURI) { firstDefault = el.namespaceURI; break; }
  }
  const name = (el) => {
    if (html) return el.localName;
    if (el.prefix) return el.prefix + ':' + el.localName;
    if (!el.namespaceURI) return el.localName;
    return el.namespaceURI === firstDefault ? '_:' + el.localName : "*[local-name()='" + el.localName + "']";
  };
  // Browsers add <tbody> to tables; Hurl's HTML parser does not, so leave it out of paths.
  const skip = (el) => html && el.localName === 'tbody' && !/<tbody/i.test(src.textContent);
  const step = (el) => {
    const n = name(el);
    const p = el.parentElement;
    if (!p) return n;
    const same = Array.from(p.children).filter((c) => name(c) === n);
    return same.length > 1 ? n + '[' + (same.indexOf(el) + 1) + ']' : n;
  };
  // VS Code merges a node's context with its ancestors': set every key (null, not
  // undefined), so an attribute inside a leaf doesn't inherit the leaf's normalize-space().
  const ctx = (node, xpath, value, expr) => node.setAttribute('data-vscode-context', JSON.stringify({
    webviewSection: 'xmlValue', xpath, expr: expr ?? null, value: value === undefined ? null : JSON.stringify(value), preventDefaultContextMenuItems: true
  }));
  const tag = (el) => html ? el.localName : el.nodeName;
  const span = (cls, text) => { const s = document.createElement('span'); s.className = cls; s.textContent = text; return s; };
  const open = (el, path) => {
    const frag = document.createDocumentFragment();
    frag.append(span('tag', '<' + tag(el)));
    for (const a of Array.from(el.attributes)) {
      const at = span('attr', ' ' + a.name + '=');
      at.append(span('s', JSON.stringify(a.value)));
      // Namespace declarations are not attributes in XPath.
      if (a.name !== 'xmlns' && !a.name.startsWith('xmlns:')) ctx(at, path + '/@' + a.name, a.value);
      frag.append(at);
    }
    frag.append(span('tag', '>'));
    return frag;
  };
  const render = (el, path) => {
    count++;
    const kids = Array.from(el.children);
    if (kids.length === 0) {
      const leaf = span('leaf', '');
      // normalize-space() matches what the tree shows, whatever the indentation.
      const text = el.textContent.replace(/[ \\t\\r\\n]+/g, ' ').trim();
      leaf.append(open(el, path), span('s', text), span('tag', '</' + tag(el) + '>'));
      ctx(leaf, path, text, 'normalize-space(' + path + ')');
      return leaf;
    }
    const d = document.createElement('details');
    d.open = count < 200;
    const sum = document.createElement('summary');
    sum.append(open(el, path), span('t', ' ' + kids.length + (kids.length === 1 ? ' child' : ' children')));
    ctx(sum, path);
    d.append(sum);
    const ul = document.createElement('ul');
    // Mixed content: text between child elements is shown in place, as \`text()[n]\`.
    let textIndex = 0;
    for (const k of Array.from(el.childNodes)) {
      if (count >= MAX) { ul.append(span('muted', '… more nodes: see Raw')); break; }
      if (k.nodeType === 3 || k.nodeType === 4) {
        textIndex++;
        const text = k.nodeValue.replace(/[ \\t\\r\\n]+/g, ' ').trim();
        if (!text) continue;
        const li = document.createElement('li');
        const t = span('s', text);
        li.append(t);
        const at = path + '/text()[' + textIndex + ']';
        ctx(t, at, text, 'normalize-space(' + at + ')');
        ul.append(li);
        continue;
      }
      if (k.nodeType !== 1) continue;
      const li = document.createElement('li');
      if (skip(k)) {
        for (const g of Array.from(k.children)) {
          const gi = document.createElement('li');
          gi.append(render(g, path + '/' + step(g)));
          ul.append(gi);
        }
        continue;
      }
      li.append(render(k, path + '/' + step(k)));
      ul.append(li);
    }
    d.append(ul);
    return d;
  };
  const root = doc.documentElement;
  if (!root) return showRaw('Nothing to show: see Raw.');
  host.append(render(root, '/' + step(root)));
})();
`;
