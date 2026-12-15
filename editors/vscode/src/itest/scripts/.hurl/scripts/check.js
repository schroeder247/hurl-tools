/** @param {HurlAfterContext} ctx */
export async function after({ request, response, test, expect, vars, secrets, cookies }) {
    const echo = response.json();
    await test("signed", () => expect(echo.headers["x-sig"]).toBe(".hurl/.env|before"));
    await test("old header removed", () => expect(echo.headers["x-old"]).toBeFalsy());
    await test("page added", () => expect(echo.url).toContain("page=2"));
    await test("body from the chained capture", () => expect(JSON.parse(echo.body).id).toBe(42));
    await test("login cookie reused", () => expect(echo.headers.cookie ?? "").toContain("sid=s-1"));
    await test("sent as changed", () => expect(request.headers.get("x-sig")).toBeDefined());
    await test("fails on purpose", () => expect(response.status).toBe(418));
    vars.persist("last_user", 42, { local: true });
    secrets.set("api_token", "tok-from-hook");
    cookies.set("theme", "dark", { domain: "127.0.0.1" });
}
