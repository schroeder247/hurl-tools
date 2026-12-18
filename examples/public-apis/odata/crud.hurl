# Create, update and delete a person on TripPin (OData v4, read-write sample service).
# Hooks: workspace identify.js + project session.js on every request, plus the ones below.

# @name create
# @before writes-allowed.js
# @after created.js
POST {{base}}/People
{
  "UserName": "adalove",
  "FirstName": "Ada",
  "LastName": "Lovelace",
  "Emails": ["ada@example.com"],
  "AddressInfo": [],
  "Gender": "Female"
}
HTTP 201
[Captures]
etag: header "ETag"

# The first attempt has no If-Match and gets 428; precondition.js retries with the ETag.
# @name rename
# @before if-match.js
# @onError precondition.js
PATCH {{base}}/People('{{user}}')
{ "FirstName": "Augusta" }
HTTP 204

# @name read
GET {{base}}/People('adalove')
HTTP *
[Asserts]
jsonpath "$.FirstName" == "Augusta"

# @name delete
# @before if-match.js
# @onError precondition.js
DELETE {{base}}/People('adalove')
HTTP 204

# @after check-gone.js
GET {{base}}/People('adalove')
HTTP 204
