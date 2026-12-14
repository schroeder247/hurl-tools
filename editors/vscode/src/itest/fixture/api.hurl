GET {{host}}/hello
HTTP 200
[Captures]
greeting: body
[Asserts]
body == "hi"

GET {{host}}/hello?again={{greeting}}
HTTP 200
