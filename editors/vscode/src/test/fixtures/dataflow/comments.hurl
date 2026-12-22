GET {{host}}/login # sign in first
[Options] # for this and later requests
variable: tenant=acme
[Cookies] # sent with it
theme: dark
HTTP 200 # fine
[Captures] # kept
token: jsonpath "$.token"
[Asserts]
body contains ```
GET {{host}}/not-a-request
```

GET {{host}}/me
X-Tenant: {{tenant}}
Authorization: Bearer {{token}}
HTTP 200
