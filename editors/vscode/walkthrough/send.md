# Send a request

```hurl
GET {{host}}/users/1
HTTP 200
[Captures]
user_id: jsonpath "$.id"
```

- **Send** (Ctrl+Enter / Cmd+Enter) runs the request under the cursor and reuses captures from earlier runs.
- **Run to here** runs every request above it first, so captures are fresh.
- **Debug** steps through requests with breakpoints.
- Status and timing appear at the end of the request line after a run.
