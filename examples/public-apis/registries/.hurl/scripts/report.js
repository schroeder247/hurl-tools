// @after on the last request: read the earlier step and this run's variables.
const found = JSON.parse(vars.get("found"));
console.info(Object.entries(found).map(([k, v]) => `${k}@${v}`).join(" "));

test("the first step, by name and by 1-based index", () => {
  expect(steps.npm.captures.express_version).toBe(found["npm:express"]);
  expect(steps[1].response.status).toBe(200);
});
test("requests on PyPI matches the helper", () => {
  expect(response.json().info.version).toBe(found["pypi:requests"]);
});
test("PyPI sends JSON", () => {
  expect(response.headers.get("Content-Type")).toMatch(/json/);
});
