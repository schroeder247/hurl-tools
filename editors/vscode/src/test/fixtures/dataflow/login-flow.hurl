# @name login
POST {{host}}/login
{"user": "{{user}}", "password": "{{password}}"}
HTTP 200
[Captures]
token: jsonpath "$.token"
user_id: jsonpath "$.id"

# @name me
# @before bearer.js
GET {{host}}/users/{{user_id}}
HTTP 200
[Asserts]
jsonpath "$.id" == {{user_id}}

# @name orders
# @after pick.js
GET {{host}}/orders
[Cookies]
theme: dark
HTTP 200

GET {{host}}/orders/{{order}}
```
note {{note}}
```
HTTP 200
