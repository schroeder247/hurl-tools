# @name <script>alert(1)</script>
GET {{host}}/nasty # what "breaks" <this>
[Options] # for the ones after it
variable: tenant=acme
HTTP 200 # fine
[Captures] # one with odd text
odd: jsonpath "$.nl"

GET {{host}}/echo/{{tenant}}?b=<b>
HTTP 200

GET {{host}}/skipped
[Options]
skip: true
HTTP 500
