// A plain script: no export, the context is in scope.
const sig = "plain-" + request.method;
vars.set("sig", sig);
