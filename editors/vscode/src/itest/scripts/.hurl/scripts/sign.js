/** @param {HurlBeforeContext} ctx */
export function before({ request, project, vars, cookies, hurl, run }) {
    request.headers.set("X-Sig", `${project.sources.host}|${run.phase}`);
    request.headers.delete("X-Old");
    request.query.set("page", 2);
    request.body.set({ id: Number(vars.get("user_id")), nonce: hurl.newUuid().length });
    vars.set("sid_seen", cookies.get("sid") ?? "none");
}
