// OData refuses PATCH and DELETE without an ETag (428). precondition.js fetches one on a
// 428 and retries with it; this sends it.
if (vars.has("if_match")) request.headers.set("If-Match", vars.get("if_match"));
