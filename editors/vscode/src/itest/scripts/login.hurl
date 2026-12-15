POST {{host}}/login
HTTP 200
[Captures]
user_id: jsonpath "$.user.id"
