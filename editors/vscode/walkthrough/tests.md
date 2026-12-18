# Test and automate

Every `.hurl` file is a test, and every request in it a child
test, in the **Testing** view.

- Run a folder, a file or one request.
- Failed asserts show at the assert line and in **Problems**.
- The same files run in CI with `hurl-tools run`.
  **Add CI Workflow** writes the workflow for you.

## Assert anything

```hurl
GET {{host}}/users/1
HTTP 200
[Asserts]
jsonpath "$.name" == "Ada"
header "Content-Type" contains "json"
duration < 500
```

`Ctrl+Space` in `[Asserts]` lists every query and predicate.
