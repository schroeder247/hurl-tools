# Send a request

```hurl
GET {{host}}/users/1
HTTP 200
[Captures]
user_id: jsonpath "$.id"
```

| Do this | How |
|---|---|
| Send one request | **Send** above it, or `Ctrl+Enter` |
| Run the whole file | **Run All**, or `Ctrl+Alt+Enter` |
| Run with captures fresh | **Run to Here** |
| Step through | **Debug** (breakpoints on requests) |

On Mac use `Cmd` for `Ctrl`.

After a run, status and time show at the end of the request
line, and `{{user_id}}` works in every later request.
Hover a `{{variable}}` to see its value and where it comes from.
