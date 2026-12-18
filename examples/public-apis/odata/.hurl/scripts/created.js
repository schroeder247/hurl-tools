// @after: compare what came back with what was sent, and keep the ETag for later requests.
const sent = request.body.json();
const person = response.json();

test("created as sent", () => {
  expect(person.UserName).toBe(sent.UserName);
  expect(person.Emails).toEqual(sent.Emails);
  expect(person).toHaveProperty("Concurrency");
});
test("ETag header matches the body", () => {
  expect(response.headers.get("ETag")).toBe(person["@odata.etag"]);
});
vars.set("user", person.UserName);
