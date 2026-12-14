# @before sign.js
GET {{host}}/signed
x-sig: {{sig}}
HTTP 200
