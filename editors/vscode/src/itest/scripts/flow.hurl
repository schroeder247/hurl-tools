# @name login
POST {{host}}/login
HTTP 200
[Captures]
user_id: jsonpath "$.user.id"

# @before sign.js
# @after check.js
POST {{host}}/echo?q=1
X-Old: 1
{"original": true}
HTTP 200
