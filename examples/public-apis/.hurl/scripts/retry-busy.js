// Workspace-wide: public APIs rate-limit and hiccup. Retry those, leave real failures alone.
const busy = [429, 502, 503, 504];
if (event.canRetry && (event.kind === "httpError" || busy.includes(event.status))) {
  console.warn(`${event.path}: ${event.status ?? event.message}, retrying (${event.retriesLeft} left)`);
  retry();
}
