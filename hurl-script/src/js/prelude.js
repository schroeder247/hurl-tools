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
      toBeNull: () => check(actual === null, "to be null"),
      toBeGreaterThan: (v) => check(actual > v, `to be greater than ${show(v)}`),
      toBeLessThan: (v) => check(actual < v, `to be less than ${show(v)}`),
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

  const headerApi = (headers) => ({
    get: (name) => headers.find((h) => h.name.toLowerCase() === String(name).toLowerCase())?.value,
    all: () => headers.map((h) => ({ ...h })),
  });

  globalThis.__hurlInvoke = async (mod, raw) => {
    const input = JSON.parse(raw);
    const logs = [];
    const tests = [];
    const setVars = {};
    const log = (level) => (...args) => logs.push({ level, message: format(args) });
    globalThis.console = {
      log: log("info"),
      info: log("info"),
      debug: log("debug"),
      warn: log("warn"),
      error: log("error"),
    };

    const vars = Object.freeze({
      get: (name) => (name in setVars ? setVars[name] : input.vars[name]),
      has: (name) => name in setVars || name in input.vars,
      set: (name, value) => {
        if (!/^[A-Za-z_][A-Za-z0-9_-]*$/.test(String(name))) {
          throw new Error(`invalid variable name ${show(name)}`);
        }
        setVars[name] = value;
      },
      all: () => ({ ...input.vars, ...setVars }),
    });
    const secrets = Object.freeze({ get: (name) => input.secrets[name] });
    const request = Object.freeze({ ...input.request });
    const response = input.response
      ? Object.freeze({
          status: input.response.status,
          headers: headerApi(input.response.headers ?? []),
          text: () => input.response.body ?? "",
          json: () => JSON.parse(input.response.body ?? "null"),
        })
      : undefined;
    const test = async (name, fn) => {
      try {
        await fn();
        tests.push({ name: String(name), passed: true });
      } catch (e) {
        tests.push({ name: String(name), passed: false, message: String(e?.message ?? e) });
      }
    };

    const fn = mod[input.phase] ?? mod.default?.[input.phase];
    if (typeof fn !== "function") {
      throw new Error(`${input.script} has no exported ${input.phase}() function`);
    }
    await fn({ request, response, vars, secrets, test, expect: (v) => makeExpect(v), profile: input.profile });
    return JSON.stringify({ vars: setVars, tests, logs });
  };
})();
