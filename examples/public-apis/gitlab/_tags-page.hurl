# @library
# Helper for follow-pages.js: one page of tags.
GET {{gitlab}}/projects/{{project}}/repository/tags?order_by=updated&per_page={{per_page}}&page={{page}}
HTTP 200
[Captures]
names: jsonpath "$[*].name"
next: header "X-Next-Page"
