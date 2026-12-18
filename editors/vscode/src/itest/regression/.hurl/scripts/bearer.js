/** @param {HurlBeforeContext} ctx */
export function before({ request, vars }) {
    request.headers.set("Authorization", `Bearer ${vars.get("token")}`);
}
