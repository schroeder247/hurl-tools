# @library
# Helper: one PyPI package's latest version and the Python it needs.
GET {{pypi}}/{{package}}/json
HTTP 200
[Captures]
version: jsonpath "$.info.version"
python: jsonpath "$.info.requires_python"
