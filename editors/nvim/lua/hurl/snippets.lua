-- Hurl snippets for LuaSnip
-- Load with: require("hurl.snippets").setup()

local M = {}

function M.setup()
    local ok, ls = pcall(require, "luasnip")
    if not ok then
        return
    end

    local s = ls.snippet
    local t = ls.text_node
    local i = ls.insert_node
    local c = ls.choice_node
    local fmt = require("luasnip.extras.fmt").fmt

    -- Helper to create multiline snippets
    local function lines(...)
        local result = {}
        for _, line in ipairs({ ... }) do
            table.insert(result, line)
            table.insert(result, "")
        end
        table.remove(result) -- Remove trailing empty
        return result
    end

    ls.add_snippets("hurl", {
        -- ==================== CRUD OPERATIONS (Most Common) ====================

        s("get", fmt([[
GET {{{{{}}}}/{}
HTTP {}
]], { i(1, "host"), i(2, "resource"), i(3, "200") })),

        s("getid", fmt([[
GET {{{{{}}}}}/{}/{}
HTTP {}
[Asserts]
jsonpath "$.id" == {}
]], { i(1, "host"), i(2, "resource"), i(3, "id"), i(4, "200"), i(5, "1") })),

        s("post", fmt([[
POST {{{{{}}}}/{}
Content-Type: application/json
{{
  "{}": "{}"
}}
HTTP {}
]], { i(1, "host"), i(2, "resource"), i(3, "name"), i(4, "value"), i(5, "201") })),

        s("put", fmt([[
PUT {{{{{}}}}}/{}/{}
Content-Type: application/json
{{
  "{}": "{}"
}}
HTTP {}
]], { i(1, "host"), i(2, "resource"), i(3, "id"), i(4, "name"), i(5, "value"), i(6, "200") })),

        s("patch", fmt([[
PATCH {{{{{}}}}}/{}/{}
Content-Type: application/json
{{
  "{}": "{}"
}}
HTTP {}
]], { i(1, "host"), i(2, "resource"), i(3, "id"), i(4, "field"), i(5, "newValue"), i(6, "200") })),

        s("delete", fmt([[
DELETE {{{{{}}}}}/{}/{}
HTTP {}
]], { i(1, "host"), i(2, "resource"), i(3, "id"), i(4, "204") })),

        -- ==================== AUTHENTICATION ====================

        s("bearer", fmt([[
{} {{{{{}}}}}/{}
Authorization: Bearer {{{{{}}}}}
HTTP {}
]], { c(1, { t("GET"), t("POST"), t("PUT"), t("DELETE") }), i(2, "host"), i(3, "endpoint"), i(4, "token"), i(5, "200") })),

        s("apikey", fmt([[
{} {{{{{}}}}}/{}
X-API-Key: {{{{{}}}}}
HTTP {}
]], { c(1, { t("GET"), t("POST") }), i(2, "host"), i(3, "endpoint"), i(4, "api_key"), i(5, "200") })),

        s("basic", fmt([[
{} {{{{{}}}}}/{}
[BasicAuth]
{{{{{}}}}}: {{{{{}}}}}
HTTP {}
]], { c(1, { t("GET"), t("POST") }), i(2, "host"), i(3, "endpoint"), i(4, "username"), i(5, "password"), i(6, "200") })),

        s("oauth", fmt([[
# OAuth2 Token Request
POST {{{{{}}}}}/oauth/token
Content-Type: application/x-www-form-urlencoded
[FormParams]
grant_type: {}
client_id: {{{{{}}}}}
client_secret: {{{{{}}}}}
HTTP 200
[Captures]
access_token: jsonpath "$.access_token"

# Use the token
GET {{{{{}}}}}/{}
Authorization: Bearer {{{{access_token}}}}
HTTP 200
]], { i(1, "auth_host"), i(2, "client_credentials"), i(3, "client_id"), i(4, "client_secret"), i(5, "api_host"), i(6, "endpoint") })),

        -- ==================== JSON ====================

        s("postjson", fmt([[
POST {{{{{}}}}}/{}
Content-Type: application/json
{{
  "{}": "{}",
  "{}": {}
}}
HTTP {}
]], { i(1, "host"), i(2, "endpoint"), i(3, "key"), i(4, "value"), i(5, "key2"), i(6, "123"), i(7, "200") })),

        s("assertjson", fmt([[
[Asserts]
jsonpath "$.{}" == "{}"
jsonpath "$.{}" count == {}
jsonpath "$.{}" exists
]], { i(1, "field"), i(2, "value"), i(3, "array"), i(4, "10"), i(5, "nested.field") })),

        -- ==================== QUERY PARAMETERS ====================

        s("query", fmt([[
GET {{{{{}}}}}/{}
[QueryStringParams]
{}: {}
{}: {}
HTTP {}
]], { i(1, "host"), i(2, "resource"), i(3, "page"), i(4, "1"), i(5, "limit"), i(6, "20"), i(7, "200") })),

        s("pagination", fmt([[
GET {{{{{}}}}}/{}
[QueryStringParams]
page: {}
per_page: {}
sort: {}
order: {}
HTTP 200
[Asserts]
jsonpath "$.data" count <= {}
]], { i(1, "host"), i(2, "resource"), i(3, "1"), i(4, "20"), i(5, "created_at"), i(6, "desc"), i(7, "20") })),

        -- ==================== CAPTURES ====================

        s("capture", fmt([[
[Captures]
{}: jsonpath "$.{}"
]], { i(1, "variable"), i(2, "path") })),

        s("captureid", fmt([[
# Create resource
POST {{{{{}}}}}/{}
Content-Type: application/json
{{
  "{}": "{}"
}}
HTTP 201
[Captures]
id: jsonpath "$.id"

# Get created resource
GET {{{{{}}}}}/{}/{{{{id}}}}
HTTP 200
[Asserts]
jsonpath "$.{}" == "{}"
]], { i(1, "host"), i(2, "resource"), i(3, "name"), i(4, "value"), i(5, "name"), i(6, "value") })),

        s("crud", fmt([[
# CREATE
POST {{{{{}}}}}/{}
Content-Type: application/json
{{
  "name": "{}"
}}
HTTP 201
[Captures]
id: jsonpath "$.id"

# READ
GET {{{{{}}}}}/{}/{{{{id}}}}
HTTP 200
[Asserts]
jsonpath "$.name" == "{}"

# UPDATE
PUT {{{{{}}}}}/{}/{{{{id}}}}
Content-Type: application/json
{{
  "name": "{}"
}}
HTTP 200

# DELETE
DELETE {{{{{}}}}}/{}/{{{{id}}}}
HTTP 204

# VERIFY DELETED
GET {{{{{}}}}}/{}/{{{{id}}}}
HTTP 404
]], { i(1, "host"), i(2, "resource"), i(3, "Test Item"), i(4, "Test Item"), i(5, "Updated Item") })),

        -- ==================== FORM & UPLOAD ====================

        s("form", fmt([[
POST {{{{{}}}}}/{}
Content-Type: application/x-www-form-urlencoded
[FormParams]
{}: {}
{}: {}
HTTP {}
]], { i(1, "host"), i(2, "endpoint"), i(3, "field1"), i(4, "value1"), i(5, "field2"), i(6, "value2"), i(7, "200") })),

        s("upload", fmt([[
POST {{{{{}}}}}/{}
[MultipartFormData]
{}: file,{};
{}: {}
HTTP {}
]], { i(1, "host"), i(2, "upload"), i(3, "file"), i(4, "path/to/file.pdf"), i(5, "description"), i(6, "File description"), i(7, "200") })),

        -- ==================== STATUS ASSERTIONS ====================

        s("assert200", t({ "[Asserts]", "status >= 200", "status < 300" })),
        s("assert201", t({ "HTTP 201", "[Asserts]", 'header "Location" exists', 'jsonpath "$.id" exists' })),
        s("assert401", t({ "HTTP 401", "[Asserts]", 'header "WWW-Authenticate" exists' })),
        s("assert404", t({ "HTTP 404", "[Asserts]", 'jsonpath "$.error" contains "not found"' })),
        s("assert429", t({ "HTTP 429", "[Asserts]", 'header "Retry-After" exists', 'header "X-RateLimit-Remaining" == "0"' })),

        -- ==================== OPTIONS ====================

        s("retry", fmt([[
{} {{{{{}}}}}/{}
[Options]
retry: {}
retry-interval: {}
HTTP 200
]], { c(1, { t("GET"), t("POST") }), i(2, "host"), i(3, "endpoint"), i(4, "3"), i(5, "1000") })),

        s("insecure", t({ "[Options]", "insecure: true" })),
        s("redirect", t({ "[Options]", "location: true", "max-redirs: 10" })),

        -- ==================== SPECIALIZED ====================

        s("graphql", fmt([[
POST {{{{{}}}}}/{}
Content-Type: application/json
{{
  "query": "{}"
}}
HTTP 200
[Asserts]
jsonpath "$.errors" not exists
jsonpath "$.data" exists
]], { i(1, "host"), i(2, "graphql"), i(3, "query { users { id name } }") })),

        s("health", fmt([[
GET {{{{{}}}}}/{}
HTTP 200
[Asserts]
jsonpath "$.status" == "{}"
]], { i(1, "host"), i(2, "health"), i(3, "ok") })),

        s("cors", fmt([[
OPTIONS {{{{{}}}}}/{}
Origin: {}
Access-Control-Request-Method: {}
HTTP 200
[Asserts]
header "Access-Control-Allow-Origin" exists
header "Access-Control-Allow-Methods" contains "{}"
]], { i(1, "host"), i(2, "endpoint"), i(3, "https://example.com"), i(4, "POST"), i(5, "POST") })),

        -- ==================== TESTING ====================

        s("duration", fmt([[
[Asserts]
duration < {}
]], { i(1, "1000") })),

        s("regex", fmt([[
[Asserts]
jsonpath "$.{}" matches "{}"
]], { i(1, "field"), i(2, "^[a-z]+$") })),

        s("cookie", fmt([[
[Asserts]
cookie "{}" exists
cookie "{}[HttpOnly]" exists
cookie "{}[Secure]" exists
]], { i(1, "session"), i(2, "session"), i(3, "session") })),

        s("var", fmt([[{{{{{}}}}}]], { i(1, "variable") })),
    })
end

return M
