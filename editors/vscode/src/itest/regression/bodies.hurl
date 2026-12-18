# Every body type Hurl supports, against the mock echo endpoint.
# @name jsonBody
POST {{host}}/echo
Content-Type: application/json
{"name": "Ada", "role": "{{role}}", "n": {{limit}}, "nested": {"a": [1, 2, 3]}}
HTTP 200
[Asserts]
jsonpath "$.contentType" == "application/json"
jsonpath "$.body" contains "\"role\": \"admin\""

# @name xmlBody
POST {{host}}/echo
Content-Type: application/xml
<?xml version="1.0"?>
<user><name>Ada</name><role>admin</role></user>
HTTP 200
[Asserts]
jsonpath "$.body" contains "<role>admin</role>"

# @name formBody
POST {{host}}/echo
[Form]
name: Ada Lovelace
role: {{role}}
emoji: café ✓
HTTP 200
[Asserts]
jsonpath "$.contentType" == "application/x-www-form-urlencoded"
jsonpath "$.body" contains "name=Ada%20Lovelace"

# @name multipart
POST {{host}}/echo
[Multipart]
field1: value1
doc: file,data/note.txt;
pic: file,data/img.png; image/png
json: file,data/payload.json; application/json
HTTP 200
[Asserts]
jsonpath "$.contentType" startsWith "multipart/form-data"
jsonpath "$.body" contains "plain text upload"
jsonpath "$.body" contains "image/png"

# @name multilineRaw
POST {{host}}/echo
Content-Type: text/plain
```
line one {{role}}
line two
```
HTTP 200
[Asserts]
jsonpath "$.body" matches /^line one admin\r?\nline two\r?\n$/

# @name multilineJson
POST {{host}}/echo
```json
{"fenced": true}
```
HTTP 200
[Asserts]
jsonpath "$.body" contains "fenced"

# @name graphql
POST {{host}}/graphql
```graphql
query Users($limit: Int) {
  users(limit: $limit) { id name }
}

variables {
  "limit": {{limit}}
}
```
HTTP 200
[Asserts]
jsonpath "$.data.echo.query" contains "users(limit"
jsonpath "$.data.echo.variables.limit" == 5

# @name oneline
POST {{host}}/echo
`single line {{role}}`
HTTP 200
[Asserts]
jsonpath "$.body" == "single line admin"

# @name base64
POST {{host}}/echo
base64,SGVsbG8gd29ybGQ=;
HTTP 200
[Asserts]
jsonpath "$.body" == "Hello world"

# @name hex
POST {{host}}/echo
hex,48656c6c6f;
HTTP 200
[Asserts]
jsonpath "$.body" == "Hello"

# @name fileBody
POST {{host}}/echo
Content-Type: application/json
file,data/payload.json;
HTTP 200
[Asserts]
jsonpath "$.body" contains "from file"

# @name query
GET {{host}}/echo
[Query]
user: {{user}}
multi: 1
multi: 2
HTTP 200
[Asserts]
jsonpath "$.queryRaw" contains "thomas%20o%27neil"
