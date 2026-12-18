# @name wrongStatus
GET {{host}}/users/1
HTTP 201

# @name wrongBody
GET {{host}}/users/1
HTTP 200
[Asserts]
jsonpath "$.name" == "Grace"
jsonpath "$.missing" exists
