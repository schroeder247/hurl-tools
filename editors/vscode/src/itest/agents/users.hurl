# @name list
GET {{host}}/users
HTTP 200

# @name create
POST {{host}}/users
{"name": "Ada"}
HTTP 201
