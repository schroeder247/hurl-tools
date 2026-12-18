# @library
# Helper: one JSR package's latest version.
GET {{jsr}}/{{package}}/meta.json
HTTP 200
[Captures]
version: jsonpath "$.latest"
