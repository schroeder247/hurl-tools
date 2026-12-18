// @before: query parameters from variables, added by the script instead of the file.
request.query.set("per_page", vars.get("per_page"));
request.query.set("sort", "desc");
