GET https://example.com/a
HTTP 200
[Captures]
a: body

POST https://example.com/b
Content-Type: application/json
{ "a": "{{a}}", "b": "{{b}}" }
HTTP *
[Captures]
b: header "X-B"


GET https://example.com/c/{{b}}
