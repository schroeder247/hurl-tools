GET {{host}}/hello
HTTP 200
[Asserts]
body == "not hi"
