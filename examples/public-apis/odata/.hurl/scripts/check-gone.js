// @after: TripPin answers 204 with no body for a key that doesn't exist.
test("deleted person is gone", () => {
  expect(response.status).toBe(204);
  expect(response.text()).toBe("");
});
test("steps see the create from this run", () => {
  expect(steps.create.fromCache).toBe(false);
  expect(steps.create.response.json().UserName).toBe(vars.get("user"));
});
