# Scripts, when you need code

Put a comment above a request:

```hurl
# @before sign.js
GET {{host}}/me
HTTP 200
```

The script lives in `.hurl/scripts/` and is plain
JavaScript, with no imports or exports:

```js
const t = vars.get("token");
request.headers.set(
  "Authorization", `Bearer ${t}`);
```

| Comment | Runs | Has |
|---|---|---|
| `@before` | before sending | `request` |
| `@after` | after the response | `response` |
| `@onError` | on a failure | `retry()` |

Scripts get IntelliSense from your last responses, and you can
set breakpoints in them. They run inside `hurl-tools`, so CI
behaves the same.
