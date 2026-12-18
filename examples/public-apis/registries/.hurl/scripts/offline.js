// @before: the offline profile runs nothing that needs the network.
if (vars.get("offline") === "true") hurl.stop("offline profile");
