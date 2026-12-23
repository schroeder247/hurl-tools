# Which lines start a request. The runner, the editor's language server, the VS Code
# extension and the Neovim plugin must all find the ones listed in requests.json.
GET http://localhost/one
HTTP 200

LOCK {{host}}/two
Depth: 0
HTTP *

# GET http://localhost/in-a-comment
POST https://localhost/three
```
GET http://localhost/in-a-body
# ``` closes it, comment or not
PURGE {{host}}/four
HTTP {{status}}
[Asserts]
body == ```GET http://localhost/in-an-assert
PUT http://localhost/still-in-it
```
OK then
get http://localhost/in-small-letters

SEARCH {{host}}/five
```json {} ```
HTTP 200

  VIEW /six
QUERY localhost/seven
X-2 http://localhost/not-a-method
GET
