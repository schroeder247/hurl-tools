const id = "trace-" + vars.get("user_id");
request.headers.set("X-Trace", id);
console.log("sending", request.method, "as", id);
