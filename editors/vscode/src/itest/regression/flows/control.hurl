# @name list
# @after fanout.js
GET {{host}}/users
HTTP 200

# @name maybe
# @before skipper.js
GET {{host}}/status/500
HTTP 200

# @name flaky
# @onError retry.js
GET {{host}}/flaky
HTTP 200

# @name gone
# @onError giveup.js
GET {{host}}/status/503
HTTP 200
