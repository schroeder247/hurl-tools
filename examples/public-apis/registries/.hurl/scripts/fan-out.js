// @after on the first request: run one helper per package, from a plain JavaScript list.
const wanted = {
  npm: ["express", "lodash", "typescript"],
  pypi: ["requests", "httpx"],
  jsr: ["@std/path"],
};

const found = {};
for (const [registry, packages] of Object.entries(wanted)) {
  for (const pkg of packages) {
    const r = hurl.run(`_${registry}.hurl`, { vars: { package: pkg }, key: `${registry}:${pkg}` });
    test(`${registry} ${pkg} resolves`, () => expect(r.passed).toBe(true));
    found[`${registry}:${pkg}`] = r.captures.version;
  }
}

test("express from the helper matches this request", () => {
  expect(found["npm:express"]).toBe(response.json().version);
});

vars.set("found", JSON.stringify(found));
// Kept for the next run and for IntelliSense: .hurl/.env.local (gitignored).
vars.persist("last_express", found["npm:express"], { local: true });
