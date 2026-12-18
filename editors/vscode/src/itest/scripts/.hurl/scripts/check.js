// A plain script: it runs top to bottom after the response, with everything in scope.
const echo = response.json();
test("signed", () => expect(echo.headers["x-sig"]).toBe(".hurl/.env|before"));
test("old header removed", () => expect(echo.headers["x-old"]).toBeFalsy());
test("page added", () => expect(echo.url).toContain("page=2"));
test("body from the chained capture", () => expect(JSON.parse(echo.body).id).toBe(42));
test("login cookie reused", () => expect(echo.headers.cookie ?? "").toContain("sid=s-1"));
test("sent as changed", () => expect(request.headers.get("x-sig")).toBeDefined());
test("fails on purpose", () => expect(response.status).toBe(418));
vars.persist("last_user", 42, { local: true });
secrets.set("api_token", "tok-from-hook");
cookies.set("theme", "dark", { domain: "127.0.0.1" });
