// @before the first write: the readonly profile runs none of this file.
if (vars.get("readonly") === "true") hurl.stop("readonly profile: this file writes");
