# Helper for precondition.js: the current ETag of one person.
GET {{base}}/People('{{user}}')
HTTP 200
[Captures]
etag: header "ETag"
