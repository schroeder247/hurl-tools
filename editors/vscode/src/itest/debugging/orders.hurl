# @name login
POST {{host}}/login
HTTP 200
[Captures]
token: jsonpath "$.token"
user_id: jsonpath "$.user.id"

# @name create
# @before trace.js
POST {{host}}/orders
Authorization: Bearer {{token}}
{
  "items": [{ "sku": "tea", "qty": 2 }]
}
HTTP 201
[Captures]
order_id: jsonpath "$.id"

# @name check
GET {{host}}/orders/{{order_id}}
Authorization: Bearer {{token}}
HTTP 200
[Asserts]
jsonpath "$.status" == "shipped"

# @name after
GET {{host}}/orders/{{order_id}}
Authorization: Bearer {{token}}
HTTP 200
