// Workspace-wide: every request in every project says who it is and gets a request id.
// A project's own scripts run after this one.
request.headers.set("User-Agent", `${vars.get("client")}/${hurl.version}`);
request.headers.set("X-Request-Id", hurl.newUuid());
