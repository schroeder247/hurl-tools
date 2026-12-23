// Runs before every hook. Builds the context a hook receives and collects what it returns.
// The isolate has no file system, network or process access: only what this file provides.
"use strict";

(() => {
  const format = (args) =>
    args
      .map((a) => {
        if (typeof a === "string") return a;
        if (a instanceof Error) return a.stack ?? String(a);
        try {
          return JSON.stringify(a);
        } catch {
          return String(a);
        }
      })
      .join(" ");

  const show = (v) => {
    try {
      return JSON.stringify(v);
    } catch {
      return String(v);
    }
  };

  const deepEqual = (a, b) => {
    if (Object.is(a, b)) return true;
    if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
    if (Array.isArray(a) !== Array.isArray(b)) return false;
    const ka = Object.keys(a);
    const kb = Object.keys(b);
    return ka.length === kb.length && ka.every((k) => deepEqual(a[k], b[k]));
  };

  const matchesObject = (a, e) => {
    if (e === null || typeof e !== "object") return deepEqual(a, e);
    if (a === null || typeof a !== "object") return false;
    if (Array.isArray(e)) {
      return Array.isArray(a) && a.length === e.length && e.every((v, i) => matchesObject(a[i], v));
    }
    return Object.keys(e).every((k) => k in a && matchesObject(a[k], e[k]));
  };

  const makeExpect = (actual, negate = false) => {
    const check = (ok, what) => {
      if (ok === negate) {
        throw new Error(`expected ${show(actual)} ${negate ? "not " : ""}${what}`);
      }
    };
    const api = {
      toBe: (v) => check(Object.is(actual, v), `to be ${show(v)}`),
      toEqual: (v) => check(deepEqual(actual, v), `to equal ${show(v)}`),
      toBeTruthy: () => check(!!actual, "to be truthy"),
      toBeFalsy: () => check(!actual, "to be falsy"),
      toBeDefined: () => check(actual !== undefined, "to be defined"),
      toBeUndefined: () => check(actual === undefined, "to be undefined"),
      toBeNull: () => check(actual === null, "to be null"),
      toBeGreaterThan: (v) => check(actual > v, `to be greater than ${show(v)}`),
      toBeLessThan: (v) => check(actual < v, `to be less than ${show(v)}`),
      toBeGreaterThanOrEqual: (v) => check(actual >= v, `to be greater than or equal to ${show(v)}`),
      toBeLessThanOrEqual: (v) => check(actual <= v, `to be less than or equal to ${show(v)}`),
      toContain: (v) => check(actual != null && actual.includes(v), `to contain ${show(v)}`),
      toMatch: (re) => check(new RegExp(re).test(String(actual)), `to match ${String(re)}`),
      toHaveLength: (n) => check(actual != null && actual.length === n, `to have length ${n}`),
      // A key, a dotted path ("data.items.0.id") or an array of keys, as in Jest; with a
      // second argument, the value there must equal it.
      toHaveProperty: (path, ...value) => {
        const keys = Array.isArray(path) ? path : String(path).split(".");
        let at = actual;
        let found = true;
        for (const k of keys) {
          if (at == null || !Object.prototype.hasOwnProperty.call(Object(at), k)) {
            found = false;
            break;
          }
          at = at[k];
        }
        const ok = found && (value.length === 0 || deepEqual(at, value[0]));
        check(ok, `to have property ${show(path)}${value.length ? ` equal to ${show(value[0])}` : ""}`);
      },
      // Every property of `expected` is in the value (deeply); others may be there too.
      toMatchObject: (expected) => check(matchesObject(actual, expected), `to match object ${show(expected)}`),
      toBeCloseTo: (v, digits = 2) => check(Math.abs(actual - v) < 10 ** -digits / 2, `to be close to ${show(v)}`),
      toBeNaN: () => check(Number.isNaN(actual), "to be NaN"),
    };
    if (!negate) {
      Object.defineProperty(api, "not", { get: () => makeExpect(actual, true) });
    }
    return api;
  };

  const lower = (s) => String(s).toLowerCase();
  const NAME = /^[A-Za-z_][A-Za-z0-9_-]*$/;
  const checkName = (what, name) => {
    if (!NAME.test(String(name))) throw new Error(`invalid ${what} name ${show(name)}`);
  };
  const noNewline = (what, v) => {
    if (/[\r\n]/.test(v)) throw new Error(`${what} can't contain a line break`);
    return v;
  };

  // A part of a cookie must fit on its line of the jar and in a Cookie header, as in
  // `hurl-tools cookies set`.
  const cookiePart = (what, v, bad) => {
    const text = noNewline("cookie", String(v));
    const c = [...text].find((ch) => /\p{Cc}/u.test(ch) || bad.includes(ch));
    if (c !== undefined) throw new Error(`a cookie's ${what} can't contain ${show(c)}`);
    return text;
  };
  const cookieExpires = (v) => {
    const at = Math.floor(v instanceof Date ? v.getTime() / 1000 : Number(v));
    if (!Number.isSafeInteger(at)) throw new Error("a cookie's expires is a Date or a Unix time in seconds");
    return at;
  };

  // Base64 without atob/btoa, which a bare isolate may not have.
  const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const fromBase64 = (text) => {
    const clean = String(text).replace(/[^A-Za-z0-9+/]/g, "");
    const out = new Uint8Array(Math.floor((clean.length * 3) / 4));
    let bits = 0, acc = 0, n = 0;
    for (const ch of clean) {
      acc = (acc << 6) | B64.indexOf(ch);
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        out[n++] = (acc >> bits) & 0xff;
      }
    }
    return out.subarray(0, n);
  };
  const utf8 = (text) => {
    const out = [];
    for (const ch of String(text)) {
      let c = ch.codePointAt(0);
      if (c < 0x80) out.push(c);
      else if (c < 0x800) out.push(0xc0 | (c >> 6), 0x80 | (c & 63));
      else if (c < 0x10000) out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
      else out.push(0xf0 | (c >> 18), 0x80 | ((c >> 12) & 63), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
    }
    return new Uint8Array(out);
  };

  // A read-only list of name/value pairs looked up without regard to case.
  const pairsApi = (list) => ({
    get: (name) => list.find((h) => lower(h.name) === lower(name))?.value,
    getAll: (name) => list.filter((h) => lower(h.name) === lower(name)).map((h) => h.value),
    has: (name) => list.some((h) => lower(h.name) === lower(name)),
    all: () => list.map((h) => ({ ...h })),
    toObject: () => Object.fromEntries(list.map((h) => [h.name, h.value])),
  });
  // The line of a script that called into this file, for the run log: the first frame of
  // the stack in the scripts folder (`scriptsUrl`), so a shared module counts as itself.
  let scriptsUrl = "";
  const place = () => {
    try {
      const at = scriptsUrl && ops.op_hurl_place(scriptsUrl);
      if (!at) return undefined;
      const colon = at.lastIndexOf(":");
      return { script: decodeURIComponent(at.slice(0, colon)), line: Number(at.slice(colon + 1)) };
    } catch {
      return undefined; // Without a place, the change still counts.
    }
  };

  // The same list, changeable: each change is also recorded for the runner.
  const editablePairs = (list, edits, what) => {
    const api = pairsApi(list);
    const drop = (name) => {
      for (let i = list.length - 1; i >= 0; i--) if (lower(list[i].name) === lower(name)) list.splice(i, 1);
    };
    return Object.freeze({
      ...api,
      set: (name, value) => {
        noNewline(what, String(name));
        const v = noNewline(what, String(value));
        drop(name);
        list.push({ name: String(name), value: v });
        edits.push({ op: "set", name: String(name), value: v, at: place() });
      },
      add: (name, value) => {
        noNewline(what, String(name));
        const v = noNewline(what, String(value));
        list.push({ name: String(name), value: v });
        edits.push({ op: "add", name: String(name), value: v, at: place() });
      },
      delete: (name) => {
        drop(name);
        edits.push({ op: "delete", name: String(name), at: place() });
      },
    });
  };
  const bodyApi = (text, base64) => ({
    text: () => text ?? "",
    json: () => JSON.parse(text ?? "null"),
    bytes: () => (base64 != null ? fromBase64(base64) : utf8(text ?? "")),
  });

  const responseApi = (r) =>
    Object.freeze({
      status: r.status,
      version: r.version,
      url: r.url,
      headers: Object.freeze(pairsApi(r.headers ?? [])),
      cookies: Object.freeze((r.cookies ?? []).map((c) => Object.freeze({ ...c }))),
      timings: r.timings ? Object.freeze({ ...r.timings }) : undefined,
      certificate: r.certificate ? Object.freeze({ ...r.certificate }) : undefined,
      redirects: Object.freeze(
        (r.redirects ?? []).map((x) =>
          Object.freeze({ url: x.url, status: x.status, headers: Object.freeze(pairsApi(x.headers ?? [])) }),
        ),
      ),
      ...bodyApi(r.body, r.bodyBase64),
    });

  const sentRequestApi = (q) =>
    Object.freeze({
      file: q.file,
      index: q.index,
      line: q.line,
      method: q.method,
      url: q.url,
      urlTemplate: q.urlTemplate,
      sent: !!q.sent,
      headers: Object.freeze(pairsApi(q.headers ?? [])),
      query: Object.freeze(pairsApi(q.query ?? [])),
      cookies: Object.freeze(pairsApi(q.cookies ?? [])),
      body: Object.freeze(bodyApi(q.body, null)),
    });

  // The request of a before hook: every part can change.
  const pendingRequestApi = (q, edits) => {
    const mark = (part) => {
      const at = place();
      if (at) (edits.at ??= {})[part] = at;
    };
    const headers = (q.headers ?? []).map((h) => ({ ...h }));
    const query = (q.query ?? []).map((h) => ({ ...h }));
    let method = q.method;
    let url = q.url;
    let body = q.body;
    const req = {
      file: q.file,
      index: q.index,
      line: q.line,
      urlTemplate: q.urlTemplate,
      sent: false,
      headers: editablePairs(headers, (edits.headers = []), "header"),
      query: editablePairs(query, (edits.query = []), "query parameter"),
      cookies: Object.freeze(pairsApi(q.cookies ?? [])),
      body: Object.freeze({
        ...bodyApi(undefined, null),
        text: () => body ?? "",
        json: () => JSON.parse(body ?? "null"),
        bytes: () => utf8(body ?? ""),
        set: (value) => {
          mark("body");
          if (typeof value === "string") {
            body = value;
            edits.body = value;
          } else {
            body = JSON.stringify(value, null, 2);
            edits.body = body;
            edits.contentType = "application/json";
          }
        },
      }),
    };
    Object.defineProperty(req, "method", {
      enumerable: true,
      get: () => method,
      set: (m) => {
        if (!/^[A-Za-z]+$/.test(String(m))) throw new Error(`invalid method ${show(m)}`);
        method = String(m).toUpperCase();
        edits.method = method;
        mark("method");
      },
    });
    Object.defineProperty(req, "url", {
      enumerable: true,
      get: () => url,
      set: (u) => {
        url = noNewline("url", String(u));
        edits.url = url;
        mark("url");
      },
    });
    return Object.seal(req);
  };

  // ---- Standard globals a bare isolate lacks: TextEncoder/TextDecoder, btoa/atob and a
  // Web Crypto subset (digest, HMAC, random values). Hashing runs in Rust (crypto.rs).
  const core = globalThis.Deno?.core;
  const ops = core?.ops ?? {};
  const domError = (name, message) => {
    const e = new Error(message);
    e.name = name;
    return e;
  };
  const toBase64 = (bytes, url = false) => {
    let out = "";
    for (let i = 0; i < bytes.length; i += 3) {
      const n = (bytes[i] << 16) | ((bytes[i + 1] ?? 0) << 8) | (bytes[i + 2] ?? 0);
      out += B64[(n >> 18) & 63] + B64[(n >> 12) & 63];
      out += i + 1 < bytes.length ? B64[(n >> 6) & 63] : "=";
      out += i + 2 < bytes.length ? B64[n & 63] : "=";
    }
    return url ? out.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "") : out;
  };
  const encodeUtf8 = (text) => (core?.encode ? core.encode(String(text)) : utf8(text));
  // A BufferSource (ArrayBuffer or a view on one) as bytes.
  const bufferSource = (data, what) => {
    if (data instanceof ArrayBuffer) return new Uint8Array(data);
    if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    throw new TypeError(`${what}: expected an ArrayBuffer or a typed array, got ${typeof data === "string" ? "a string (encode it with new TextEncoder().encode(text))" : show(data)}`);
  };
  // For hurl.hash/hmac: text (UTF-8) as well.
  const anyBytes = (data, what) => {
    if (data == null) throw new TypeError(`${what} is ${data}${what.endsWith("key") ? " (is the secret set?)" : ""}`);
    return typeof data === "string" ? encodeUtf8(data) : bufferSource(data, what);
  };
  const copyBuffer = (bytes) => bytes.slice().buffer;
  const HASHES = ["SHA-1", "SHA-256", "SHA-384", "SHA-512"];
  const hashName = (alg, what) => {
    const raw = typeof alg === "string" ? alg : alg?.name;
    const key = String(raw ?? "").replace(/[-_]/g, "").toUpperCase();
    const found = HASHES.find((h) => h.replace("-", "") === key);
    if (!found) throw domError("NotSupportedError", `${what}: unsupported hash ${show(raw)} (use ${HASHES.join(", ")})`);
    return found;
  };
  const encodeOutput = (bytes, encoding, what) => {
    switch (encoding ?? "hex") {
      case "hex":
        return [...bytes].map((x) => x.toString(16).padStart(2, "0")).join("");
      case "base64":
        return toBase64(bytes);
      case "base64url":
        return toBase64(bytes, true);
      case "bytes":
        return bytes;
      default:
        throw new TypeError(`${what}: unknown encoding ${show(encoding)} (use "hex", "base64", "base64url" or "bytes")`);
    }
  };
  const digestBytes = (alg, bytes) => new Uint8Array(ops.op_hurl_digest(alg, bytes));
  const hmacBytes = (alg, key, bytes) => new Uint8Array(ops.op_hurl_hmac(alg, key, bytes));

  if (typeof globalThis.TextEncoder !== "function") {
    globalThis.TextEncoder = class TextEncoder {
      get encoding() {
        return "utf-8";
      }
      encode(input = "") {
        return encodeUtf8(input);
      }
    };
  }
  if (typeof globalThis.TextDecoder !== "function") {
    globalThis.TextDecoder = class TextDecoder {
      #fatal;
      constructor(label = "utf-8", options = {}) {
        if (!/^\s*(utf-?8|unicode-1-1-utf-8)\s*$/i.test(String(label))) {
          throw new RangeError(`TextDecoder: only utf-8 is supported in hooks, not ${show(label)}`);
        }
        this.#fatal = !!options?.fatal;
      }
      get encoding() {
        return "utf-8";
      }
      get fatal() {
        return this.#fatal;
      }
      decode(input = new Uint8Array(0)) {
        let bytes = bufferSource(input, "TextDecoder.decode");
        // The byte order mark is not part of the text.
        if (bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) bytes = bytes.subarray(3);
        const text = core.decode(bytes);
        if (this.#fatal && text.includes("\uFFFD")) {
          // Valid UTF-8 encodes back to the same bytes; bad bytes became U+FFFD.
          const again = encodeUtf8(text);
          if (again.length !== bytes.length || again.some((b, i) => b !== bytes[i])) {
            throw new TypeError("TextDecoder.decode: the data is not valid UTF-8");
          }
        }
        return text;
      }
    };
  }
  if (typeof globalThis.btoa !== "function") {
    globalThis.btoa = (data) => {
      const s = String(data);
      const bytes = new Uint8Array(s.length);
      for (let i = 0; i < s.length; i++) {
        const c = s.charCodeAt(i);
        if (c > 0xff) throw domError("InvalidCharacterError", "btoa: the string has characters outside Latin-1 (encode it as UTF-8 first)");
        bytes[i] = c;
      }
      return toBase64(bytes);
    };
  }
  if (typeof globalThis.atob !== "function") {
    globalThis.atob = (data) => {
      const s = String(data).replace(/[\t\n\f\r ]/g, "");
      if (/[^A-Za-z0-9+/=]/.test(s) || s.length % 4 === 1) throw domError("InvalidCharacterError", "atob: the string is not valid base64");
      const bytes = fromBase64(s);
      let out = "";
      for (let i = 0; i < bytes.length; i += 8192) out += String.fromCharCode(...bytes.subarray(i, i + 8192));
      return out;
    };
  }

  // Web Crypto, the part request signing needs. Keys keep their bytes out of reach.
  const keyBytes = new WeakMap();
  class CryptoKey {
    constructor() {
      throw new TypeError("Illegal constructor: use crypto.subtle.importKey()");
    }
  }
  const makeKey = (bytes, hash, extractable, usages) => {
    const key = Object.create(CryptoKey.prototype);
    Object.defineProperties(key, {
      type: { value: "secret", enumerable: true },
      extractable: { value: !!extractable, enumerable: true },
      algorithm: { value: Object.freeze({ name: "HMAC", hash: Object.freeze({ name: hash }), length: bytes.length * 8 }), enumerable: true },
      usages: { value: Object.freeze([...usages]), enumerable: true },
    });
    keyBytes.set(key, bytes.slice());
    return Object.freeze(key);
  };
  const hmacKey = (key, usage, what) => {
    const bytes = keyBytes.get(key);
    if (!bytes) throw new TypeError(`${what}: expected a CryptoKey from crypto.subtle.importKey()`);
    if (!key.usages.includes(usage)) throw domError("InvalidAccessError", `${what}: the key's usages don't include "${usage}"`);
    return bytes;
  };
  const checkHmac = (alg, what) => {
    const name = typeof alg === "string" ? alg : alg?.name;
    if (String(name).toUpperCase() !== "HMAC") throw domError("NotSupportedError", `${what}: only HMAC is supported in hooks, not ${show(name)}`);
  };
  const supported = "digest, importKey, exportKey, sign and verify (HMAC)";
  const unsupported = (name) => () => Promise.reject(domError("NotSupportedError", `crypto.subtle.${name} is not available in hooks; they support ${supported}`));
  const subtle = Object.freeze({
    digest: async (algorithm, data) => copyBuffer(digestBytes(hashName(algorithm, "crypto.subtle.digest"), bufferSource(data, "crypto.subtle.digest"))),
    importKey: async (format, keyData, algorithm, extractable, keyUsages) => {
      if (format !== "raw") throw domError("NotSupportedError", `crypto.subtle.importKey: only the "raw" format is supported in hooks, not ${show(format)}`);
      checkHmac(algorithm, "crypto.subtle.importKey");
      const hash = hashName(algorithm?.hash, "crypto.subtle.importKey");
      const usages = [...(keyUsages ?? [])];
      const bad = usages.find((u) => u !== "sign" && u !== "verify");
      if (bad) throw new SyntaxError(`crypto.subtle.importKey: an HMAC key can't be used to ${show(bad)}`);
      const bytes = bufferSource(keyData, "crypto.subtle.importKey");
      if (bytes.length === 0) throw new TypeError("crypto.subtle.importKey: the key is empty");
      return makeKey(bytes, hash, extractable, usages);
    },
    exportKey: async (format, key) => {
      if (format !== "raw") throw domError("NotSupportedError", `crypto.subtle.exportKey: only the "raw" format is supported in hooks, not ${show(format)}`);
      const bytes = keyBytes.get(key);
      if (!bytes) throw new TypeError("crypto.subtle.exportKey: expected a CryptoKey");
      if (!key.extractable) throw domError("InvalidAccessError", "crypto.subtle.exportKey: the key is not extractable");
      return copyBuffer(bytes);
    },
    sign: async (algorithm, key, data) => {
      checkHmac(algorithm, "crypto.subtle.sign");
      const bytes = hmacKey(key, "sign", "crypto.subtle.sign");
      return copyBuffer(hmacBytes(key.algorithm.hash.name, bytes, bufferSource(data, "crypto.subtle.sign")));
    },
    verify: async (algorithm, key, signature, data) => {
      checkHmac(algorithm, "crypto.subtle.verify");
      const bytes = hmacKey(key, "verify", "crypto.subtle.verify");
      return ops.op_hurl_hmac_verify(
        key.algorithm.hash.name,
        bytes,
        bufferSource(data, "crypto.subtle.verify"),
        bufferSource(signature, "crypto.subtle.verify"),
      );
    },
    encrypt: unsupported("encrypt"),
    decrypt: unsupported("decrypt"),
    generateKey: unsupported("generateKey"),
    deriveKey: unsupported("deriveKey"),
    deriveBits: unsupported("deriveBits"),
    wrapKey: unsupported("wrapKey"),
    unwrapKey: unsupported("unwrapKey"),
  });
  const INTEGER_ARRAYS = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, BigInt64Array, BigUint64Array];
  const getRandomValues = (array) => {
    if (!INTEGER_ARRAYS.some((T) => array instanceof T)) {
      throw domError("TypeMismatchError", "crypto.getRandomValues: expected an integer typed array");
    }
    if (array.byteLength > 65536) throw domError("QuotaExceededError", "crypto.getRandomValues: at most 65536 bytes at a time");
    if (!ops.op_hurl_random(new Uint8Array(array.buffer, array.byteOffset, array.byteLength))) {
      throw new Error("crypto.getRandomValues: the system's random generator failed");
    }
    return array;
  };
  if (ops.op_hurl_digest) {
    Object.defineProperty(globalThis, "crypto", {
      value: Object.freeze({ subtle, getRandomValues, randomUUID: () => uuid() }),
      writable: true,
      configurable: true,
    });
    globalThis.CryptoKey = CryptoKey;
  }

  // URL and URLSearchParams, as in browsers and Node. The parsing is Rust's (url_ops.rs).
  class URLSearchParams {
    #list = [];
    #url = null;
    constructor(init = "") {
      if (typeof init === "object" && init !== null) {
        const pairs = typeof init[Symbol.iterator] === "function" ? [...init] : Object.entries(init);
        for (const pair of pairs) {
          const [name, value, ...rest] = pair;
          if (value === undefined || rest.length) throw new TypeError("URLSearchParams: each pair needs a name and a value");
          this.#list.push([String(name), String(value)]);
        }
      } else {
        this.#list = JSON.parse(ops.op_hurl_query_parse(String(init).replace(/^\?/, "")));
      }
    }
    // The searchParams of a URL: `changed` gets the query after each change.
    static linked(search, changed) {
      const p = new URLSearchParams(search);
      p.#url = changed;
      return [p, (next) => (p.#list = new URLSearchParams(next).#list)];
    }
    #changed() {
      this.#url?.(this.toString());
    }
    get size() {
      return this.#list.length;
    }
    get(name) {
      return this.#list.find(([n]) => n === String(name))?.[1] ?? null;
    }
    getAll(name) {
      return this.#list.filter(([n]) => n === String(name)).map(([, v]) => v);
    }
    has(name, value) {
      return this.#list.some(([n, v]) => n === String(name) && (value === undefined || v === String(value)));
    }
    append(name, value) {
      this.#list.push([String(name), String(value)]);
      this.#changed();
    }
    set(name, value) {
      const at = this.#list.findIndex(([n]) => n === String(name));
      if (at < 0) {
        this.#list.push([String(name), String(value)]);
      } else {
        this.#list[at] = [String(name), String(value)];
        this.#list = this.#list.filter(([n], i) => i <= at || n !== String(name));
      }
      this.#changed();
    }
    delete(name, value) {
      this.#list = this.#list.filter(([n, v]) => n !== String(name) || (value !== undefined && v !== String(value)));
      this.#changed();
    }
    sort() {
      this.#list.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
      this.#changed();
    }
    forEach(fn, self) {
      for (const [name, value] of this) fn.call(self, value, name, this);
    }
    *entries() {
      for (const [name, value] of this.#list) yield [name, value];
    }
    *keys() {
      for (const [name] of this.#list) yield name;
    }
    *values() {
      for (const [, value] of this.#list) yield value;
    }
    [Symbol.iterator]() {
      return this.entries();
    }
    toString() {
      return ops.op_hurl_query_encode(JSON.stringify(this.#list));
    }
    toJSON() {
      return this.toString();
    }
  }
  const linkedParams = URLSearchParams.linked;
  delete URLSearchParams.linked;
  const parseUrl = (url, base) => {
    const raw = ops.op_hurl_url_parse(String(url), base === undefined ? null : String(base));
    return raw ? JSON.parse(raw) : undefined;
  };
  class URL {
    #parts;
    #params;
    #follow;
    constructor(url, base) {
      this.#parts = parseUrl(url, base);
      if (!this.#parts) {
        const why = /^\{\{/.test(String(url)) ? " (its first {{variable}} has no value yet)" : "";
        throw new TypeError(`Invalid URL: ${show(String(url))}${why}`);
      }
    }
    static canParse(url, base) {
      return parseUrl(url, base) !== undefined;
    }
    static parse(url, base) {
      return URL.canParse(url, base) ? new URL(url, base) : null;
    }
    static part(url, name) {
      return url.#parts[name];
    }
    static change(url, name, value) {
      const raw = ops.op_hurl_url_set(url.#parts.href, name, String(value));
      if (!raw) throw new TypeError(`Invalid URL: ${show(String(value))}`);
      url.#parts = JSON.parse(raw);
      if (name === "href" || name === "search") url.#follow?.(url.#parts.search);
    }
    get searchParams() {
      if (!this.#params) {
        [this.#params, this.#follow] = linkedParams(this.#parts.search, (query) => {
          this.#parts = JSON.parse(ops.op_hurl_url_set(this.#parts.href, "search", query));
        });
      }
      return this.#params;
    }
    get origin() {
      return this.#parts.origin;
    }
    toString() {
      return this.#parts.href;
    }
    toJSON() {
      return this.#parts.href;
    }
  }
  {
    const { part, change } = URL;
    for (const name of ["href", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash"]) {
      Object.defineProperty(URL.prototype, name, {
        enumerable: true,
        configurable: true,
        get() {
          return part(this, name);
        },
        set(value) {
          change(this, name, value);
        },
      });
    }
    // Only for this file.
    delete URL.part;
    delete URL.change;
  }
  if (ops.op_hurl_url_parse) {
    globalThis.URL ??= URL;
    globalThis.URLSearchParams ??= URLSearchParams;
  }

  // setTimeout and setInterval. A hook is done when its timers are, as a Node program is:
  // __hurlInvoke waits for them, within the hook's time limit.
  const timers = new Map();
  let timerId = 0;
  let timerError = null;
  let timersDone = null;
  const endTimer = (id) => {
    timers.delete(id);
    if (timers.size === 0) timersDone?.();
  };
  const startTimer = (repeat) => (fn, delay = 0, ...args) => {
    if (typeof fn !== "function") throw new TypeError(`${repeat ? "setInterval" : "setTimeout"}: the first argument must be a function`);
    const id = ++timerId;
    const call = async () => {
      try {
        await fn(...args);
      } catch (e) {
        timerError ??= { error: e };
        if (repeat) globalThis.clearInterval(id);
      }
      if (!repeat) endTimer(id);
    };
    timers.set(id, core.createTimer(call, Math.max(0, Number(delay) || 0), undefined, repeat, true, false));
    return id;
  };
  const clearTimer = (id) => {
    const timer = timers.get(id);
    if (timer) {
      core.cancelTimer(timer);
      endTimer(id);
    }
  };
  const settleTimers = async () => {
    if (timers.size) await new Promise((done) => (timersDone = done));
    if (timerError) throw timerError.error;
  };
  if (core?.createTimer) {
    globalThis.setTimeout ??= startTimer(false);
    globalThis.setInterval ??= startTimer(true);
    globalThis.clearTimeout ??= clearTimer;
    globalThis.clearInterval ??= clearTimer;
  }
  if (core?.structuredClone) {
    globalThis.structuredClone ??= (value) => core.structuredClone(value);
  }

  const uuid = () => {
    const b = new Uint8Array(16);
    if (globalThis.crypto?.getRandomValues) globalThis.crypto.getRandomValues(b);
    else for (let i = 0; i < 16; i++) b[i] = Math.floor(Math.random() * 256);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    const h = [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
    return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
  };

  globalThis.__hurlInvoke = async (mod, raw) => {
    const input = JSON.parse(raw);
    scriptsUrl = input.scriptsUrl ?? "";
    const places = { vars: {}, secrets: {}, cookies: [], decision: null };
    const logs = [];
    const tests = [];
    // What a script that throws had logged and checked until then.
    globalThis.__hurlPartial = () => JSON.stringify({ logs, tests });
    const setVars = {};
    const persist = [];
    const secretWrites = {};
    const cookieEdits = [];
    const requestEdits = {};
    const log = (level) => (...args) => logs.push({ level, message: format(args) });
    globalThis.console = {
      log: log("info"),
      info: log("info"),
      debug: log("debug"),
      warn: log("warn"),
      error: log("error"),
    };

    const project = input.project ?? { variables: {}, sources: {} };
    const sources = { ...(project.sources ?? {}) };
    const varValue = (name) => (name in setVars ? setVars[name] : input.vars[name]);
    const setVar = (name, value) => {
      checkName("variable", name);
      setVars[name] = value;
      const at = place();
      if (at) places.vars[name] = at;
      else delete places.vars[name];
      sources[name] = "hook";
    };
    const vars = Object.freeze({
      get: varValue,
      has: (name) => name in setVars || name in input.vars,
      set: setVar,
      source: (name) => sources[name] ?? (name in input.vars ? "capture" : undefined),
      persist: (name, value, options) => {
        setVar(name, value);
        const local = !!options?.local;
        persist.push({ name: String(name), value, local });
      },
      all: () => ({ ...input.vars, ...setVars }),
    });
    const secretValues = { ...(input.secrets ?? {}) };
    const secrets = Object.freeze({
      get: (name) => secretValues[name],
      has: (name) => name in secretValues,
      // Values that are only kept to be redacted have no name of their own.
      names: () => Object.keys(secretValues).filter((n) => !n.startsWith("__redacted_")),
      set: (name, value) => {
        checkName("secret", name);
        secretValues[name] = String(value);
        secretWrites[name] = String(value);
        const at = place();
        if (at) places.secrets[name] = at;
      },
    });
    // project.variables.host: the resolved value; assigning sets it for this run.
    const variables = new Proxy(
      {},
      {
        get: (_, name) => (typeof name === "string" ? varValue(name) : undefined),
        set: (_, name, value) => {
          setVar(name, value);
          return true;
        },
        has: (_, name) => name in setVars || name in input.vars,
        ownKeys: () => [...new Set([...Object.keys(input.vars), ...Object.keys(setVars)])],
        getOwnPropertyDescriptor: (_, name) =>
          name in setVars || name in input.vars
            ? { enumerable: true, configurable: true, value: varValue(name) }
            : undefined,
      },
    );
    const projectApi = Object.freeze({
      root: project.root,
      scope: project.scope,
      profile: project.profile ?? input.profile,
      variables,
      sources: new Proxy(sources, { set: () => false }),
    });
    // workspace.variables.x: the top level's own values (read-only); the project's when alone.
    const ws = input.workspace;
    const workspaceApi = Object.freeze(
      ws
        ? {
            root: ws.root,
            variables: Object.freeze({ ...(ws.variables ?? {}) }),
            sources: Object.freeze({ ...(ws.sources ?? {}) }),
            levels: Object.freeze((ws.levels ?? []).map((l) => Object.freeze({ root: l.root, variables: Object.freeze({ ...l.variables }) }))),
          }
        : { root: project.root, variables, sources: projectApi.sources, levels: Object.freeze([]) },
    );

    const jar = (input.cookies ?? []).map((c) => ({ ...c }));
    const matches = (c, name, domain) =>
      c.name === name && (domain == null || c.domain.replace(/^\./, "") === String(domain).replace(/^\./, ""));
    const cookies = Object.freeze({
      get: (name, domain) => jar.find((c) => matches(c, name, domain))?.value,
      find: (name, domain) => {
        const c = jar.find((x) => matches(x, name, domain));
        return c ? { ...c } : undefined;
      },
      all: (domain) => jar.filter((c) => domain == null || matches(c, c.name, domain)).map((c) => ({ ...c })),
      set: (name, value, options = {}) => {
        if (typeof name === "object") {
          options = name;
          name = options.name;
          value = options.value;
        }
        if (!options.domain && !jar.some((c) => c.name === name)) {
          throw new Error(`cookies.set(${show(name)}): give a domain for a new cookie`);
        }
        const old = jar.find((c) => matches(c, name, options.domain));
        if (name == null || name === "") throw new Error("cookies.set(): give a name");
        const path = cookiePart("path", options.path ?? old?.path ?? "/", ";");
        if (!path.startsWith("/")) throw new Error("a cookie's path starts with /");
        const cookie = {
          domain: cookiePart("domain", options.domain ?? old?.domain, "/:;# "),
          includeSubdomains: options.includeSubdomains ?? old?.includeSubdomains ?? false,
          path,
          secure: options.secure ?? old?.secure ?? false,
          httpOnly: options.httpOnly ?? old?.httpOnly ?? false,
          expires: cookieExpires(options.expires ?? old?.expires ?? 0),
          name: cookiePart("name", name, "=; "),
          value: cookiePart("value", value, ";"),
        };
        if (old) Object.assign(old, cookie);
        else jar.push(cookie);
        cookieEdits.push({ op: "set", cookie });
        places.cookies.push(place() ?? null);
      },
      delete: (name, domain) => {
        for (let i = jar.length - 1; i >= 0; i--) if (matches(jar[i], name, domain)) jar.splice(i, 1);
        cookieEdits.push({ op: "delete", name: String(name), domain: domain ?? null });
        places.cookies.push(place() ?? null);
      },
      clear: () => {
        jar.length = 0;
        cookieEdits.push({ op: "clear" });
        places.cookies.push(place() ?? null);
      },
    });

    const env = input.env ?? {};
    let skip = null;
    let stop = null;
    const runFile = (file, options = {}) => {
      if (typeof file !== "string" || !file) throw new Error("hurl.run(file): give the path of a .hurl file");
      const ops = globalThis.Deno?.core?.ops;
      if (!ops?.op_hurl_run) throw new Error("hurl.run() is not available here");
      const raw = ops.op_hurl_run(
        JSON.stringify({ file, vars: options.vars ?? {}, key: options.key ?? null, allowFailure: options.allowFailure === true, at: place() }),
      );
      const result = JSON.parse(raw);
      if (result.__error) throw new Error(`hurl.run(${show(file)}): ${result.__error}`);
      const steps = (result.steps ?? []).map((st) => Object.freeze({ ...st, captures: Object.freeze({ ...(st.captures ?? {}) }) }));
      return Object.freeze({
        ...result,
        passed: result.exitCode === 0,
        failed: result.exitCode !== 0,
        captures: Object.freeze({ ...(result.captures ?? {}) }),
        steps: Object.freeze(steps),
        step: (nameOrIndex) => steps.find((st) => st.name === nameOrIndex || st.index === nameOrIndex),
      });
    };
    const hurl = Object.freeze({
      run: runFile,
      stop: (reason) => {
        stop = String(reason ?? "stopped by a hook");
        places.decision = place() ?? null;
      },
      version: input.run?.hurlVersion,
      newUuid: uuid,
      newDate: () => new Date().toISOString(),
      getEnv: (name) => env[name],
      hash: (algorithm, data, encoding = "hex") =>
        encodeOutput(digestBytes(hashName(algorithm, "hurl.hash"), anyBytes(data, "hurl.hash")), encoding, "hurl.hash"),
      hmac: (algorithm, key, data, encoding = "hex") =>
        encodeOutput(
          hmacBytes(hashName(algorithm, "hurl.hmac"), anyBytes(key, "hurl.hmac key"), anyBytes(data, "hurl.hmac data")),
          encoding,
          "hurl.hmac",
        ),
    });
    const run = Object.freeze({ ...(input.run ?? {}), phase: input.phase });

    const request =
      input.phase === "before" ? pendingRequestApi(input.request, requestEdits) : sentRequestApi(input.request);
    // Requests by 1-based index and by `# @name`: the file's own, or another one's with
    // `steps.from(file)`.
    const stepsApi = (list, from) => {
      const steps = {};
      for (const s of list ?? []) {
        const step = Object.freeze({
          index: s.index,
          line: s.line,
          name: s.name,
          method: s.method,
          url: s.url,
          request: s.request ? sentRequestApi(s.request) : undefined,
          captures: Object.freeze({ ...(s.captures ?? {}) }),
          response: s.response ? responseApi(s.response) : undefined,
          fromCache: !!s.fromCache,
        });
        steps[s.index] = step;
        if (s.name) steps[s.name] = step;
      }
      // Not listed among the requests.
      if (from) Object.defineProperty(steps, "from", { value: from });
      return Object.freeze(steps);
    };
    const steps = stepsApi(input.steps, (file) => {
      if (typeof file !== "string" || !file) throw new Error("steps.from(file): give the path of a .hurl file");
      const ops = globalThis.Deno?.core?.ops;
      if (!ops?.op_hurl_run) throw new Error("steps.from() is not available here");
      const result = JSON.parse(ops.op_hurl_run(JSON.stringify({ stepsFrom: file })));
      if (result.__error) throw new Error(`steps.from(${show(file)}): ${result.__error}`);
      return stepsApi(result.steps);
    });
    const response = input.response ? responseApi(input.response) : undefined;
    // Tests a script does not await still finish before the hook's result is read.
    const pending = [];
    // The line of this hook's script an error came from (else null).
    const scriptLine = (err) => {
      const own = "/" + String(input.script ?? "").replace(/\\/g, "/");
      for (const m of String(err?.stack ?? "").matchAll(/(file:\/\/[^\s()]+?):(\d+):(\d+)/g)) {
        if (own !== "/" && decodeURI(m[1]).endsWith(own)) return Number(m[2]);
      }
      return null;
    };
    const test = (name, fn) => {
      // Where test() was called, for a failure that carries no stack of its own.
      const called = scriptLine(new Error());
      const done = (async () => {
        try {
          await fn();
          tests.push({ name: String(name), passed: true });
        } catch (e) {
          const line = scriptLine(e) ?? called;
          tests.push({
            name: String(name),
            passed: false,
            message: String(e?.message ?? e),
            ...(line != null ? { line } : {}),
          });
        }
      })();
      pending.push(done);
      return done;
    };

    // A plain script (no exports) runs as a whole; a module exports one function per phase.
    const plain = typeof mod.__hurlPlain === "function";
    const fn = plain ? mod.__hurlPlain : (mod[input.phase] ?? mod.default?.[input.phase]);
    // What an @onError script decided with retry(), skip() or abort(); a returned value wins.
    let decided = null;
    const onlyOnError = (name) => {
      if (input.phase !== "onError") throw new Error(`${name}() only works in an @onError script`);
    };
    const retry = (options = {}) => {
      onlyOnError("retry");
      places.decision = place() ?? null;
      const wait = options?.wait;
      if (wait !== undefined && !(Number(wait) >= 0 && Number.isFinite(Number(wait)))) {
        throw new Error(`retry({ wait }): give the milliseconds to wait, not ${show(wait)}`);
      }
      decided = { action: "retry", ...(options?.vars ? { vars: options.vars } : {}), ...(wait ? { wait: Number(wait) } : {}) };
    };
    const abort = (reason) => {
      onlyOnError("abort");
      places.decision = place() ?? null;
      decided = { action: "abort", ...(reason != null ? { reason: String(reason) } : {}) };
    };
    const skipRequest = (reason) => {
      places.decision = place() ?? null;
      if (input.phase === "onError") {
        decided = { action: "skip", ...(reason != null ? { reason: String(reason) } : {}) };
        return;
      }
      if (input.phase !== "before") throw new Error("skip() only works in a @before or @onError script");
      skip = String(reason ?? "skipped by a hook");
    };
    if (typeof fn !== "function") {
      const others = ["before", "after", "onError"].filter((p) => typeof (mod[p] ?? mod.default?.[p]) === "function");
      throw new Error(
        `${input.script} has no exported ${input.phase}() function` +
          (others.length ? ` (it exports ${others.map((p) => p + "()").join(", ")})` : "") +
          `. Export ${input.phase}(ctx), or write the script as plain code with no exports.`,
      );
    }
    const returned = await fn({
      event: input.event ? Object.freeze({ ...input.event }) : undefined,
      skip: skipRequest,
      retry,
      abort,
      request,
      response,
      steps,
      vars,
      secrets,
      cookies,
      project: projectApi,
      workspace: workspaceApi,
      hurl,
      run,
      test,
      expect: (v) => makeExpect(v),
      profile: projectApi.profile,
    });
    await settleTimers();
    await Promise.all(pending);
    const edits = { ...requestEdits };
    if (!edits.headers?.length) delete edits.headers;
    if (!edits.query?.length) delete edits.query;
    return JSON.stringify({
      vars: setVars,
      tests,
      logs,
      request: Object.keys(edits).length ? edits : null,
      persist,
      secrets: secretWrites,
      cookies: cookieEdits,
      places,
      skip,
      stop,
      decision:
        input.phase === "onError"
          ? typeof returned === "string"
            ? { action: returned }
            : (returned ?? decided ?? { action: "continue" })
          : null,
    });
  };
})();
