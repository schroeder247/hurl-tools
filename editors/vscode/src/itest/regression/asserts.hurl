# @name list
GET {{host}}/users
HTTP 200
[Captures]
first_id: jsonpath "$.data[0].id"
first_name: jsonpath "$.data[0].name"
[Asserts]
header "Content-Type" contains "json"
jsonpath "$.data" count == 2
jsonpath "$.data[0].tags" contains "a"
jsonpath "$.data[*].role" contains "admin"
jsonpath "$.total" isInteger
jsonpath "$.data[1].tags" isEmpty
jsonpath "$.data[0].name" matches /^A.a$/
jsonpath "$.data[0].name" not startsWith "Z"
duration < 2000
bytes count > 10
sha256 exists

# @name byId
GET {{host}}/users/{{first_id}}
HTTP 200
[Asserts]
jsonpath "$.name" == "{{first_name}}"
jsonpath "$.id" toString == "1"

# @name xml
GET {{host}}/xml
HTTP 200
[Asserts]
xpath "count(//_:book)" == 2
xpath "string(//_:book[@id='b2']/_:title)" == "Emma"

# @name html
GET {{host}}/html
HTTP 200
[Asserts]
xpath "string(//title)" == "Mock Page"
body contains "Hello"

# @name text
GET {{host}}/text
HTTP 200
[Asserts]
body contains "café ✓"
body split "\n" count == 4

# @name gzip
GET {{host}}/gzip
[Options]
compressed: true
HTTP 200
[Asserts]
jsonpath "$.zipped" == true

# @name redirect
GET {{host}}/redirect
[Options]
location: true
HTTP 200
[Asserts]
url endsWith "/users/1"
redirects count == 1

# @name notFound
GET {{host}}/users/99
HTTP 404

# @name bytes
GET {{host}}/bytes
HTTP 200
[Asserts]
bytes count == 6
bytes startsWith hex,000102;

# @name png
GET {{host}}/png
HTTP 200
[Asserts]
header "Content-Type" == "image/png"

# @name large
GET {{host}}/large
HTTP 200
[Asserts]
jsonpath "$.items" count == 5000
jsonpath "$.items[4999].nested.deep.v" == 9998
