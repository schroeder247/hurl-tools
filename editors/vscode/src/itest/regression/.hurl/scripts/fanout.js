/** @param {HurlAfterContext} ctx */
export async function after({ response, hurl, vars, test, expect }) {
    const names = [];
    for (const u of response.json().data) {
        const r = hurl.run("flows/_user.hurl", { vars: { id: u.id }, key: `user=${u.id}` });
        names.push(r.captures.name);
    }
    vars.set("names", names.join(","));
    await test("fan-out got both names", () => expect(names.join(",")).toBe("Ada,Linus"));
}
