# @library
# Helper: one npm package's latest version and licence.
GET {{npm}}/{{package}}/latest
HTTP 200
[Captures]
version: jsonpath "$.version"
license: jsonpath "$.license"
