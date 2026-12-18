# Login sets a cookie and a token; later requests reuse both.
# @name login
POST {{host}}/login
HTTP 200
[Captures]
token: jsonpath "$.token"
user_id: jsonpath "$.user.id"
[Asserts]
cookie "sid" == "s-123"
cookie "sid[HttpOnly]" exists

# @name meCookie
GET {{host}}/me
HTTP 200
[Asserts]
jsonpath "$.cookie" contains "sid=s-123"

# @name meBearer
# @before bearer.js
GET {{host}}/me
HTTP 200
[Asserts]
jsonpath "$.auth" startsWith "Bearer tok-"
