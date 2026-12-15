# @name first
GET {{host}}/json
HTTP 200
[Captures]
id: jsonpath "$.id"

GET {{host}}/hello?id={{id}}
HTTP 200
