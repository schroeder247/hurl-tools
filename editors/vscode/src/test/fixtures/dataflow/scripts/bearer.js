request.headers.set("Authorization", `Bearer ${vars.get("token")}`);
cookies.set("trace", "1");
