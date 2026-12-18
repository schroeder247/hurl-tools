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
      toHaveProperty: (k) => check(actual != null && Object.prototype.hasOwnProperty.call(actual, k), `to have property ${show(k)}`),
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
        edits.push({ op: "set", name: String(name), value: v });
      },
      add: (name, value) => {
        noNewline(what, String(name));
        const v = noNewline(what, String(value));
        list.push({ name: String(name), value: v });
        edits.push({ op: "add", name: String(name), value: v });
      },
      delete: (name) => {
        drop(name);
        edits.push({ op: "delete", name: String(name) });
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
      },
    });
    Object.defineProperty(req, "url", {
      enumerable: true,
      get: () => url,
      set: (u) => {
        url = noNewline("url", String(u));
        edits.url = url;
      },
    });
    return Object.seal(req);
  };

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
    const logs = [];
    const tests = [];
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
      names: () => Object.keys(secretValues),
      set: (name, value) => {
        checkName("secret", name);
        secretValues[name] = String(value);
        secretWrites[name] = String(value);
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
        const cookie = {
          domain: options.domain ?? old?.domain,
          includeSubdomains: options.includeSubdomains ?? old?.includeSubdomains ?? false,
          path: options.path ?? old?.path ?? "/",
          secure: options.secure ?? old?.secure ?? false,
          httpOnly: options.httpOnly ?? old?.httpOnly ?? false,
          expires: options.expires instanceof Date ? Math.floor(options.expires.getTime() / 1000) : (options.expires ?? old?.expires ?? 0),
          name: String(name),
          value: noNewline("cookie", String(value)),
        };
        if (old) Object.assign(old, cookie);
        else jar.push(cookie);
        cookieEdits.push({ op: "set", cookie });
      },
      delete: (name, domain) => {
        for (let i = jar.length - 1; i >= 0; i--) if (matches(jar[i], name, domain)) jar.splice(i, 1);
        cookieEdits.push({ op: "delete", name: String(name), domain: domain ?? null });
      },
      clear: () => {
        jar.length = 0;
        cookieEdits.push({ op: "clear" });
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
        JSON.stringify({ file, vars: options.vars ?? {}, key: options.key ?? null }),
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
      },
      version: input.run?.hurlVersion,
      newUuid: uuid,
      newDate: () => new Date().toISOString(),
      getEnv: (name) => env[name],
    });
    const run = Object.freeze({ ...(input.run ?? {}), phase: input.phase });

    const request =
      input.phase === "before" ? pendingRequestApi(input.request, requestEdits) : sentRequestApi(input.request);
    // Other requests of the file, by 1-based index and by `# @name`.
    const steps = {};
    for (const s of input.steps ?? []) {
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
    Object.freeze(steps);
    const response = input.response ? responseApi(input.response) : undefined;
    // Tests a script does not await still finish before the hook's result is read.
    const pending = [];
    const test = (name, fn) => {
      const done = (async () => {
        try {
          await fn();
          tests.push({ name: String(name), passed: true });
        } catch (e) {
          tests.push({ name: String(name), passed: false, message: String(e?.message ?? e) });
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
      decided = { action: "retry", ...(options?.vars ? { vars: options.vars } : {}) };
    };
    const abort = (reason) => {
      onlyOnError("abort");
      decided = { action: "abort", ...(reason != null ? { reason: String(reason) } : {}) };
    };
    const skipRequest = (reason) => {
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
    // In a plain script every name is in scope, so one that this phase lacks explains itself.
    const unavailable = (name, where) =>
      new Proxy(
        {},
        {
          get: (_, key) => {
            if (typeof key === "symbol" || key === "then" || key === "toJSON") return undefined;
            throw new Error(`${name} is only available in ${where} scripts (this is a @${input.phase} script)`);
          },
        },
      );
    const returned = await fn({
      event: input.event
        ? Object.freeze({ ...input.event })
        : plain
          ? unavailable("event", "@onError")
          : undefined,
      skip: skipRequest,
      retry,
      abort,
      request,
      response: response ?? (plain && input.phase === "before" ? unavailable("response", "@after and @onError") : undefined),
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
