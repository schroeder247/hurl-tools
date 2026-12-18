# Sign in, then read and update the profile
POST {{host}}/api/login?lang=en
Content-Type: application/json
X-Request-Id: {{newUuid}}
{
  "email": "{{email}}",
  "remember": true,
  "retries": 3
}
HTTP 200
[Captures]
token: jsonpath "$.token"
user_id: jsonpath "$.user.id"
[Asserts]
header "Content-Type" contains "json"
jsonpath "$.user.roles" count >= 1
jsonpath "$.user" jsonpath "$.name" == "Bob"
duration < 1000


GET {{host}}/api/users/{{user_id}}
Authorization: Bearer {{token}}
Accept: application/json
[Query]
fields: name,email
expand: roles
[Options]
retry: 3
delay: 500ms
HTTP 200
[Asserts]
status == 200
jsonpath "$.id" == {{user_id}}
jsonpath "$.email" matches /^[^@]+@example\.com$/
jsonpath "$.roles" not isEmpty
