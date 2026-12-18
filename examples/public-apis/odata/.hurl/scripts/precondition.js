// @onError: 428 Precondition Required means "send If-Match", 412 means "that ETag is stale". Fetch the entity's ETag with
// a helper file and retry with it.
if ((event.status === 428 || event.status === 412) && event.canRetry) {
  const user = request.url.match(/People\('([^']+)'\)/)[1];
  retry({ vars: { if_match: hurl.run("_etag.hurl", { vars: { user }, key: user }).captures.etag } });
}
