GET {{host}}/token
HTTP 200
[Captures]
token: body redact

GET {{host}}/me
Authorization: Bearer {{token}}
HTTP 200
[Asserts]
body == "welcome"
