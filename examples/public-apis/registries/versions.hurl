# Latest versions of a few packages across three registries, one helper run per package.
# fan-out.js loops over the list with hurl.run() and saves the results with vars.persist().

# @name npm
# @before offline.js
# @after fan-out.js
GET {{npm}}/express/latest
HTTP 200
[Asserts]
jsonpath "$.name" == "express"
jsonpath "$.version" matches /^\d+\.\d+\.\d+$/
[Captures]
express_version: jsonpath "$.version"

# @name report
# @after report.js
GET {{pypi}}/requests/json
HTTP 200
[Captures]
requests_version: jsonpath "$.info.version"
