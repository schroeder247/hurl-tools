# Helper: called with an id by fanout.js
# @name get
GET {{host}}/users/{{id}}
HTTP 200
[Captures]
name: jsonpath "$.name"
