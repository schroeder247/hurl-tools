# Request form: rows written from the form, sent for real.
# @name signup
POST {{host}}/echo/signup
Accept: application/json
[Multipart]
name: Ada
HTTP 200

# @name profile
POST {{host}}/echo/profile
[FormParams]
# comments between rows stay
city: London
HTTP 200

# @name order
POST {{host}}/echo/order
Content-Type: application/json
HTTP 200
