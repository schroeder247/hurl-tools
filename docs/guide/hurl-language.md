# Hurl from basic to advanced

Everything you write in a `.hurl` file, in the order you are likely to need it. It is the same
in VS Code, in Neovim and on the command line. You can stop after any section and have
something useful.

To look one thing up, use the [Hurl language reference](../reference/hurl-language), or hover a
word in your editor.

## Basics

### A request

A method and a URL are a complete file:

```hurl
GET https://api.example.com/users/1
```

Headers go on the lines below:

```hurl
GET https://api.example.com/users/1
Accept: application/json
Accept-Language: en
```

A file can hold any number of requests, which run from top to bottom. A line that starts with
`#` is a comment.

### The response you expect

`HTTP` and a status start the response part. The request fails when the answer is another one:

```hurl
GET https://api.example.com/users/1
HTTP 200

GET https://api.example.com/users/0
HTTP 404
```

`HTTP *` accepts any status, for when an assert decides. Headers right under it must match
exactly:

```hurl
GET https://api.example.com/users/1
HTTP 200
Content-Type: application/json
```

### Asserts

An assert says what must be true of the response. It is a query (what to look at) and a
predicate (what to expect):

```hurl
GET https://api.example.com/users/1
HTTP 200
[Asserts]
jsonpath "$.name" == "Ada"
jsonpath "$.age" >= 18
jsonpath "$.email" endsWith "@example.com"
jsonpath "$.roles" contains "admin"
jsonpath "$.deleted_at" not exists
header "Cache-Control" contains "max-age"
duration < 500
```

`not` turns any predicate around. The queries you'll use most:

| Query | Looks at |
|---|---|
| `status` | The status code: `status < 300` |
| `jsonpath "$.a.b[0]"` | A value in a JSON body |
| `xpath "string(//h1)"` | A value in an XML or HTML body |
| `header "Name"` | A response header |
| `cookie "session[HttpOnly]"` | A cookie, or one of its attributes |
| `body` | The whole body, as text |
| `duration` | How long the request took, in milliseconds |

All of them: [queries](../reference/hurl-language#queries) and
[predicates](../reference/hurl-language#predicates).

### JSONPath in one minute

| Path | Finds |
|---|---|
| `$.name` | A field of the top object |
| `$.address.city` | A field inside a field |
| `$.items[0]`, `$.items[-1]` | The first and the last item |
| `$.items[*].id` | The `id` of every item |
| `$..id` | Every `id`, at any depth |
| `$.items[?(@.price > 10)]` | The items that match a condition |
| `$['first name']` | A field whose name isn't a plain word |

You rarely need to type them. After a request has been sent once, completion offers the real
keys, and in the response you can add an assert for a value directly.

### Variables

`{{name}}` works in URLs, headers, bodies and asserts:

```hurl
GET {{host}}/users/{{user_id}}
Authorization: Bearer {{token}}
HTTP 200
[Asserts]
jsonpath "$.id" == {{user_id}}
```

Without quotes a value keeps its type, so `{{user_id}}` is compared as a number. In quotes it is
text. Where values come from, and which one wins, is in [Variables and secrets](./variables).

## Everyday requests

### Query parameters

In the URL, or in a section where Hurl encodes them for you:

```hurl
GET {{host}}/search
[Query]
q: coffee & tea
sort: price
page: 2
HTTP 200
```

### Bodies

JSON goes right below the headers, and Hurl sets `Content-Type: application/json` itself:

```hurl
POST {{host}}/orders
{
  "sku": "A1",
  "quantity": 2,
  "customer": "{{user_id}}"
}
HTTP 201
```

A form, and a form with a file:

```hurl
POST {{host}}/login
[Form]
user: ada
password: {{password}}
HTTP 200

POST {{host}}/avatars
[Multipart]
name: ada
image: file,ada.png; image/png
HTTP 201
```

Text, GraphQL and files:

````hurl
POST {{host}}/notes
```
Any text, on
several lines.
```
HTTP 201

POST {{host}}/graphql
```graphql
query User($id: ID!) {
  user(id: $id) { name }
}
variables {
  "id": "{{user_id}}"
}
```
HTTP 200

PUT {{host}}/reports/march
Content-Type: application/pdf
file,march.pdf;
HTTP 200
````

A file's path starts from the `.hurl` file's folder.

### Sign in

```hurl
GET {{host}}/me
Authorization: Bearer {{token}}
HTTP 200

GET {{host}}/me
[BasicAuth]
ada: {{password}}
HTTP 200
```

For OAuth 2, API keys, JWT or AWS signatures, describe the sign-in once for the whole project
instead: see [Auth](./auth).

### Pass values on with captures

A capture keeps a value of the response as a variable for the requests after it:

```hurl
POST {{host}}/orders
{ "sku": "A1", "quantity": 2 }
HTTP 201
[Captures]
order_id: jsonpath "$.id"

GET {{host}}/orders/{{order_id}}
HTTP 200
[Asserts]
jsonpath "$.sku" == "A1"

DELETE {{host}}/orders/{{order_id}}
HTTP 204
```

A capture that finds no value fails its request, so a missing `id` shows up here and not three
requests later.

Create, read, delete: this is the shape of most API tests. Add `redact` after a capture that is
sensitive, and its value shows as `***` everywhere:

```hurl
POST {{host}}/login
{ "user": "ada", "password": "{{password}}" }
HTTP 200
[Captures]
token: jsonpath "$.token" redact
```

## Stronger tests

### Filters

A filter changes a value between the query and the predicate, or before it is captured. They
chain from left to right:

```hurl
GET {{host}}/orders/1
HTTP 200
[Asserts]
jsonpath "$.items" count == 3
jsonpath "$.tags" split "," nth 0 == "new"
jsonpath "$.total" toFloat > 10
jsonpath "$.created_at" toDate "%+" daysBeforeNow < 30
[Captures]
invoice: header "Location" regex /invoices\/(\d+)/
```

| To | Filters |
|---|---|
| Count and pick | `count`, `first`, `last`, `nth` |
| Convert | `toInt`, `toFloat`, `toString`, `toDate`, `toHex` |
| Work on text | `split`, `replace`, `replaceRegex`, `regex` |
| Encode and decode | `base64Encode`, `base64Decode`, `urlEncode`, `urlDecode`, `htmlEscape`, `htmlUnescape` |
| Work with dates | `toDate`, `dateFormat`, `daysAfterNow`, `daysBeforeNow` |
| Look inside | `jsonpath`, `xpath`, for example for JSON inside a string |

All of them: [filters](../reference/hurl-language#filters).

### Check the shape, not only values

Data changes, its shape shouldn't. These asserts keep passing when the data does change:

```hurl
GET {{host}}/orders
HTTP 200
[Asserts]
jsonpath "$.items" isList
jsonpath "$.items" count > 0
jsonpath "$.items[0].id" isInteger
jsonpath "$.items[0].created_at" isIsoDate
jsonpath "$.items[*].status" not contains "unknown"
jsonpath "$.items[0].email" matches /^[^@]+@[^@]+$/
```

### Beyond the body

```hurl
GET {{host}}/old-page
[Options]
location: true
HTTP 200
[Asserts]
redirects count == 1
redirects nth 0 location endsWith "/new-page"
url endsWith "/new-page"
certificate "Expire-Date" daysAfterNow > 14
cookie "session[Secure]" exists
cookie "session[SameSite]" == "Lax"
sha256 == hex,e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855;
```

## Advanced

### Options for one request

An `[Options]` section changes how a single request is sent:

```hurl
GET {{host}}/slow-report
[Options]
max-time: 60s
compressed: true
http2: true
HTTP 200
```

| Option | Does |
|---|---|
| `location: true` | Follows redirects |
| `retry: 10`, `retry-interval: 2s` | Sends again until the asserts pass |
| `delay: 1s` | Waits before sending |
| `max-time: 5s`, `connect-timeout: 2s` | Gives up after a while |
| `insecure: true` | Accepts any certificate, for local servers |
| `skip: true` | Leaves the request out |
| `repeat: 5` | Sends it several times |
| `output: report.pdf` | Saves the body to a file |
| `variable: page=2` | Sets a variable from here on |

All of them: [options](../reference/hurl-language#options). To set one for every request, use
[`.hurl/settings.json`](../reference/settings-json).

### Wait for something to finish

`retry` turns asserts into a condition to wait for. This one asks every two seconds, at most
thirty times, until the job is done:

```hurl
POST {{host}}/exports
HTTP 202
[Captures]
job_id: jsonpath "$.id"

GET {{host}}/exports/{{job_id}}
[Options]
retry: 30
retry-interval: 2s
HTTP 200
[Asserts]
jsonpath "$.state" == "done"
```

### Fresh values

`{{newUuid}}` and `{{newDate}}` make a new value each time they are used, which keeps test data
unique:

```hurl
POST {{host}}/users
{
  "email": "test-{{newUuid}}@example.com",
  "joined": "{{newDate}}"
}
HTTP 201
```

To use one again later, capture it from the response.

### Text that isn't a template

Inside JSON and text bodies `{{` starts a variable. An XML body is sent as it is written: to use
variables in one, put it between ` ```xml ` and ` ``` `. To send braces as they are, use a `raw`
block, which has no templates and no escapes:

````hurl
POST {{host}}/templates
```raw
Hello {{name}}, your order has shipped.
```
HTTP 201
````

### Annotations

Hurl Tools reads a few comments above a request. Plain `hurl` ignores them, so the file stays
standard:

| Comment | Does |
|---|---|
| `# @name login` | Names the request, for Test Explorer, `:Hurl find`, the graph and scripts |
| `# @before sign.js` | Runs a [script](./scripts) before sending |
| `# @after check.js` | Runs one on the response |
| `# @onError retry-503.js` | Runs one when the request fails |
| `# @auth none` | Sends it without the project's [auth](./auth) |
| `# @library` | At the top of a file: a helper, not a test of its own |

### When Hurl isn't enough

Hurl has no loops or conditions, on purpose: a file reads from top to bottom. When you need
them, a short script decides what runs next, and the requests stay plain Hurl. Start with
[Scripts and hooks](./scripts), then [Loops, retries and skips](./control-flow).

## A complete example

The pieces together: a signed-in flow that creates an order, waits for it, checks it and cleans
up.

```hurl
# @name login
POST {{host}}/login
{ "user": "{{user}}", "password": "{{password}}" }
HTTP 200
[Captures]
token: jsonpath "$.token" redact

# @name create-order
POST {{host}}/orders
Authorization: Bearer {{token}}
Idempotency-Key: {{newUuid}}
{ "sku": "A1", "quantity": 2 }
HTTP 201
[Captures]
order_id: jsonpath "$.id"
[Asserts]
header "Location" endsWith "/orders/{{order_id}}"

# @name wait-until-paid
GET {{host}}/orders/{{order_id}}
Authorization: Bearer {{token}}
[Options]
retry: 10
retry-interval: 1s
HTTP 200
[Asserts]
jsonpath "$.state" == "paid"
jsonpath "$.total" toFloat > 0

# @name clean-up
DELETE {{host}}/orders/{{order_id}}
Authorization: Bearer {{token}}
HTTP 204
```

## Next

- [Tutorials and recipes](https://github.com/schroeder247/hurl-tools/wiki): paging, polling,
  uploads and more, against real APIs.
- [Snippets](../reference/snippets) that write the common shapes for you.
- [Hurl's own documentation](https://hurl.dev/docs/hurl-file.html).
