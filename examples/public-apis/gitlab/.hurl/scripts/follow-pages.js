// @after: follow X-Next-Page for two more pages with a helper file, like a cursor loop.
const names = response.json().map((t) => t.name);
let next = response.headers.get("X-Next-Page");

for (let i = 0; i < 2 && next; i++) {
  const page = hurl.run("_tags-page.hurl", { vars: { page: next }, key: `page ${next}` });
  if (!page.passed) hurl.stop(`page ${next} failed`);
  names.push(...page.captures.names);
  next = page.captures.next;
}

test("three pages of distinct tags", () => {
  expect(names).toHaveLength(3 * Number(vars.get("per_page")));
  expect(new Set(names).size).toBe(names.length);
});
test("the query the script set was sent", () => {
  expect(request.query.get("per_page")).toBe(vars.get("per_page"));
  expect(request.url).toContain("order_by=updated");
});
console.info(`newest tags: ${names.slice(0, 3).join(", ")}`);
