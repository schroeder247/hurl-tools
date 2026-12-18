# Page through GitLab's public tag list, then call an endpoint that needs a token.

# @name tags
# @before page-size.js
# @after follow-pages.js
GET {{gitlab}}/projects/{{project}}/repository/tags
[Query]
order_by: updated
HTTP 200
[Asserts]
header "X-Next-Page" == "2"
jsonpath "$" count == {{per_page}}

# Needs a personal access token: set the gitlab_token secret (Hurl: Set Secret, or
# HURL_SECRET_gitlab_token in CI). Skipped without one.
# @before needs-token.js
GET {{gitlab}}/user
PRIVATE-TOKEN: {{gitlab_token}}
HTTP 200
[Asserts]
jsonpath "$.username" exists
