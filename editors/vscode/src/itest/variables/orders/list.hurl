GET {{host}}/customers/{{customer_id}}/orders
Authorization: Bearer {{api_token}}
[Query]
limit: {{page_size}}
HTTP 200
[Captures]
first_order: jsonpath "$[0].id"
