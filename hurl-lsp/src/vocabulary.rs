//! What the editor offers by name: sections, headers and their values, status codes, snippets.

pub(crate) const REQUEST_SECTIONS: &[(&str, &str)] = &[
    ("[QueryStringParams]", "Query string parameters (full name)"),
    ("[Query]", "Query string parameters"),
    ("[FormParams]", "Form parameters (full name)"),
    (
        "[Form]",
        "Form parameters (application/x-www-form-urlencoded)",
    ),
    ("[MultipartFormData]", "Multipart form data (full name)"),
    ("[Multipart]", "Multipart form data for file uploads"),
    ("[Cookies]", "Request cookies"),
    ("[Options]", "Request options (retry, delay, etc.)"),
    ("[BasicAuth]", "Basic authentication credentials"),
];

pub(crate) const RESPONSE_SECTIONS: &[(&str, &str)] = &[
    ("[Captures]", "Capture values from response for reuse"),
    ("[Asserts]", "Assert conditions on response"),
];

// Cookie attributes for cookie queries
pub(crate) const COOKIE_ATTRIBUTES: &[(&str, &str)] = &[
    ("[Value]", "Cookie value (default)"),
    ("[Expires]", "Expiration date"),
    ("[Max-Age]", "Max age in seconds"),
    ("[Domain]", "Cookie domain"),
    ("[Path]", "Cookie path"),
    ("[Secure]", "Secure flag (boolean)"),
    ("[HttpOnly]", "HttpOnly flag (boolean)"),
    ("[SameSite]", "SameSite policy (Strict, Lax, None)"),
];

// Certificate attributes
pub(crate) const CERTIFICATE_ATTRIBUTES: &[(&str, &str)] = &[
    ("Subject", "Certificate subject (CN, O, etc.)"),
    ("Issuer", "Certificate issuer"),
    ("Start-Date", "Certificate validity start"),
    ("Expire-Date", "Certificate expiration date"),
    ("Serial-Number", "Certificate serial number"),
    ("Subject-Alt-Name", "Certificate subject alternative names"),
    ("Value", "Certificate in PEM format"),
];

// Comprehensive HTTP status codes
pub(crate) const HTTP_STATUS_CODES: &[(u16, &str, &str)] = &[
    // 1xx Informational
    (
        100,
        "Continue",
        "Server received request headers, client should proceed",
    ),
    (
        101,
        "Switching Protocols",
        "Server is switching protocols as requested",
    ),
    (
        102,
        "Processing",
        "Server is processing the request (WebDAV)",
    ),
    (
        103,
        "Early Hints",
        "Preload resources while server prepares response",
    ),
    // 2xx Success
    (200, "OK", "Request succeeded"),
    (201, "Created", "Resource created successfully"),
    (202, "Accepted", "Request accepted for processing"),
    (
        203,
        "Non-Authoritative Information",
        "Response from transforming proxy",
    ),
    (204, "No Content", "Request succeeded, no content to return"),
    (205, "Reset Content", "Reset the document view"),
    (
        206,
        "Partial Content",
        "Partial resource returned (range request)",
    ),
    (207, "Multi-Status", "Multiple status codes (WebDAV)"),
    (
        208,
        "Already Reported",
        "Members already enumerated (WebDAV)",
    ),
    (226, "IM Used", "Response is delta encoding"),
    // 3xx Redirection
    (300, "Multiple Choices", "Multiple options for the resource"),
    (
        301,
        "Moved Permanently",
        "Resource moved permanently to new URL",
    ),
    (302, "Found", "Resource temporarily at different URL"),
    (303, "See Other", "Response at different URI (use GET)"),
    (
        304,
        "Not Modified",
        "Resource not modified since last request",
    ),
    (305, "Use Proxy", "Must access through proxy (deprecated)"),
    (
        307,
        "Temporary Redirect",
        "Temporarily at different URL (keep method)",
    ),
    (
        308,
        "Permanent Redirect",
        "Permanently at different URL (keep method)",
    ),
    // 4xx Client Errors
    (
        400,
        "Bad Request",
        "Server cannot process due to client error",
    ),
    (401, "Unauthorized", "Authentication required"),
    (402, "Payment Required", "Reserved for future use"),
    (403, "Forbidden", "Server refuses to authorize request"),
    (404, "Not Found", "Resource not found"),
    (
        405,
        "Method Not Allowed",
        "HTTP method not allowed for this resource",
    ),
    (406, "Not Acceptable", "No content matching Accept headers"),
    (
        407,
        "Proxy Authentication Required",
        "Proxy authentication needed",
    ),
    (
        408,
        "Request Timeout",
        "Server timed out waiting for request",
    ),
    (409, "Conflict", "Request conflicts with current state"),
    (410, "Gone", "Resource permanently removed"),
    (411, "Length Required", "Content-Length header required"),
    (
        412,
        "Precondition Failed",
        "Precondition in headers not met",
    ),
    (413, "Payload Too Large", "Request entity too large"),
    (414, "URI Too Long", "Request URI too long"),
    (415, "Unsupported Media Type", "Media type not supported"),
    (
        416,
        "Range Not Satisfiable",
        "Requested range not available",
    ),
    (417, "Expectation Failed", "Expect header cannot be met"),
    (418, "I'm a teapot", "I'm a teapot (RFC 2324)"),
    (
        421,
        "Misdirected Request",
        "Request directed to wrong server",
    ),
    (
        422,
        "Unprocessable Entity",
        "Request well-formed but semantic errors",
    ),
    (423, "Locked", "Resource is locked (WebDAV)"),
    (
        424,
        "Failed Dependency",
        "Request failed due to previous failure (WebDAV)",
    ),
    (
        425,
        "Too Early",
        "Server unwilling to risk processing replay",
    ),
    (
        426,
        "Upgrade Required",
        "Client should switch to different protocol",
    ),
    (428, "Precondition Required", "Request must be conditional"),
    (429, "Too Many Requests", "Rate limit exceeded"),
    (431, "Request Header Fields Too Large", "Headers too large"),
    (
        451,
        "Unavailable For Legal Reasons",
        "Blocked for legal reasons",
    ),
    // 5xx Server Errors
    (500, "Internal Server Error", "Generic server error"),
    (
        501,
        "Not Implemented",
        "Server does not support functionality",
    ),
    (502, "Bad Gateway", "Invalid response from upstream server"),
    (503, "Service Unavailable", "Server temporarily unavailable"),
    (504, "Gateway Timeout", "Upstream server timed out"),
    (
        505,
        "HTTP Version Not Supported",
        "HTTP version not supported",
    ),
    (
        506,
        "Variant Also Negotiates",
        "Transparent content negotiation loop",
    ),
    (
        507,
        "Insufficient Storage",
        "Server cannot store representation (WebDAV)",
    ),
    (508, "Loop Detected", "Infinite loop detected (WebDAV)"),
    (510, "Not Extended", "Further extensions required"),
    (
        511,
        "Network Authentication Required",
        "Network authentication needed",
    ),
];

// Common HTTP headers
// Headers sorted by popularity/frequency of use (most common first)
pub(crate) const COMMON_HEADERS: &[(&str, &str, &str, u8)] = &[
    // Most common request headers (priority 0)
    (
        "Content-Type",
        "MIME type of request body",
        "Content-Type: application/json",
        0,
    ),
    (
        "Authorization",
        "Authentication credentials",
        "Authorization: Bearer {{token}}",
        0,
    ),
    (
        "Accept",
        "Acceptable response content types",
        "Accept: application/json",
        0,
    ),
    // Common request headers (priority 1)
    (
        "Content-Length",
        "Size of request body in bytes",
        "Content-Length: 1234",
        1,
    ),
    (
        "Cookie",
        "HTTP cookies",
        "Cookie: session={{session_id}}",
        1,
    ),
    (
        "User-Agent",
        "Client identifier string",
        "User-Agent: Mozilla/5.0",
        1,
    ),
    ("Host", "Target host and port", "Host: api.example.com", 1),
    // Less common request headers (priority 2)
    (
        "Accept-Encoding",
        "Acceptable content encodings",
        "Accept-Encoding: gzip, deflate, br",
        2,
    ),
    (
        "Accept-Language",
        "Acceptable languages",
        "Accept-Language: en-US,en;q=0.9",
        2,
    ),
    (
        "Cache-Control",
        "Caching directives",
        "Cache-Control: no-cache",
        2,
    ),
    (
        "Origin",
        "Request origin for CORS",
        "Origin: https://example.com",
        2,
    ),
    (
        "Referer",
        "Previous page URL",
        "Referer: https://example.com/page",
        2,
    ),
    // Conditional headers (priority 3)
    (
        "If-Match",
        "Conditional request (ETag match)",
        "If-Match: \"abc123\"",
        3,
    ),
    (
        "If-Modified-Since",
        "Conditional request (modification date)",
        "If-Modified-Since: Sat, 01 Jan 2024 00:00:00 GMT",
        3,
    ),
    (
        "If-None-Match",
        "Conditional request (ETag no match)",
        "If-None-Match: \"abc123\"",
        3,
    ),
    (
        "Range",
        "Request specific byte range",
        "Range: bytes=0-1023",
        3,
    ),
    // Less common (priority 4)
    (
        "Accept-Charset",
        "Acceptable character sets",
        "Accept-Charset: utf-8",
        4,
    ),
    (
        "X-Requested-With",
        "Indicates AJAX request",
        "X-Requested-With: XMLHttpRequest",
        4,
    ),
    // Response headers for assertions (priority 5)
    (
        "Content-Disposition",
        "Attachment or inline display",
        "Content-Disposition: attachment",
        5,
    ),
    ("ETag", "Resource version identifier", "ETag: \"abc123\"", 5),
    ("Location", "Redirect target URL", "Location: /new-path", 5),
    (
        "Set-Cookie",
        "Set a cookie",
        "Set-Cookie: session=abc; HttpOnly",
        5,
    ),
    (
        "WWW-Authenticate",
        "Authentication method",
        "WWW-Authenticate: Bearer",
        5,
    ),
    (
        "X-RateLimit-Limit",
        "Rate limit ceiling",
        "X-RateLimit-Limit: 100",
        5,
    ),
    (
        "X-RateLimit-Remaining",
        "Remaining requests",
        "X-RateLimit-Remaining: 99",
        5,
    ),
];

// Content-Type values
pub(crate) const CONTENT_TYPES: &[(&str, &str)] = &[
    ("application/json", "JSON data"),
    ("application/xml", "XML data"),
    ("application/x-www-form-urlencoded", "Form data"),
    ("multipart/form-data", "File upload form"),
    ("text/plain", "Plain text"),
    ("text/html", "HTML document"),
    ("text/xml", "XML document"),
    ("application/javascript", "JavaScript"),
    ("application/octet-stream", "Binary data"),
    ("application/pdf", "PDF document"),
    ("image/png", "PNG image"),
    ("image/jpeg", "JPEG image"),
    ("image/gif", "GIF image"),
    ("image/svg+xml", "SVG image"),
];

// Accept-Encoding values
pub(crate) const ACCEPT_ENCODINGS: &[(&str, &str)] = &[
    ("gzip", "GNU zip compression"),
    ("deflate", "zlib deflate compression"),
    ("br", "Brotli compression"),
    ("identity", "No transformation"),
    ("*", "Any encoding"),
    ("gzip, deflate, br", "All common encodings"),
];

// Cache-Control values
pub(crate) const CACHE_CONTROLS: &[(&str, &str)] = &[
    ("no-cache", "Must revalidate before using cached copy"),
    ("no-store", "Don't cache the response"),
    ("max-age=0", "Treat as stale immediately"),
    ("max-age=3600", "Cache for 1 hour"),
    ("max-age=86400", "Cache for 1 day"),
    ("private", "Only cache in browser, not proxies"),
    ("public", "Can be cached by any cache"),
    ("must-revalidate", "Must revalidate when stale"),
    ("no-transform", "Don't transform the response"),
];

// Authorization schemes
pub(crate) const AUTH_SCHEMES: &[(&str, &str)] = &[
    ("Bearer ", "Bearer token (OAuth 2.0)"),
    ("Basic ", "Basic authentication (base64 encoded)"),
    ("Digest ", "Digest authentication"),
    ("NTLM ", "NTLM authentication (Windows)"),
    ("Negotiate ", "SPNEGO/Kerberos authentication"),
    ("AWS4-HMAC-SHA256 ", "AWS Signature Version 4"),
];

// Connection values
pub(crate) const CONNECTION_VALUES: &[(&str, &str)] = &[
    ("keep-alive", "Keep connection open for reuse"),
    ("close", "Close connection after response"),
    ("upgrade", "Request protocol upgrade"),
];

// Accept-Language common values
pub(crate) const ACCEPT_LANGUAGES: &[(&str, &str)] = &[
    ("en-US", "English (United States)"),
    ("en-GB", "English (United Kingdom)"),
    ("en", "English (generic)"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("zh-CN", "Chinese (Simplified)"),
    ("zh-TW", "Chinese (Traditional)"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("pt-BR", "Portuguese (Brazil)"),
    ("ru", "Russian"),
    ("*", "Any language"),
    ("en-US,en;q=0.9", "English US preferred, any English"),
];

// Content-Disposition values
pub(crate) const CONTENT_DISPOSITIONS: &[(&str, &str)] = &[
    ("inline", "Display in browser"),
    ("attachment", "Download as file"),
    (
        "attachment; filename=\"file.txt\"",
        "Download with filename",
    ),
    ("form-data; name=\"field\"", "Form field data"),
    (
        "form-data; name=\"file\"; filename=\"upload.txt\"",
        "Form file upload",
    ),
];

// Snippets for common patterns
pub(crate) const SNIPPETS: &[(&str, &str, &str, &str)] = &[
    // Basic requests
    ("get", "GET Request", "GET ${1:https://api.example.com}\nHTTP ${2:200}\n", "Basic GET request with status assertion"),
    ("post-json", "POST JSON", "POST ${1:https://api.example.com}\nContent-Type: application/json\n{\n  \"${2:key}\": \"${3:value}\"\n}\nHTTP ${4:201}\n", "POST request with JSON body"),
    ("post-form", "POST Form", "POST ${1:https://api.example.com}\n[Form]\n${2:field}: ${3:value}\nHTTP ${4:200}\n", "POST request with form data"),
    ("post-multipart", "POST Multipart", "POST ${1:https://api.example.com}\n[Multipart]\n${2:file}: file,${3:path/to/file};\nHTTP ${4:200}\n", "POST request with file upload"),
    ("post-file", "POST File Body", "POST ${1:https://api.example.com}\nContent-Type: ${2:application/octet-stream}\nfile,${3:path/to/file.bin};\nHTTP ${4:200}\n", "POST request with file as body"),
    ("body-file", "File Body", "file,${1:path/to/file};\n", "Use file content as request body"),
    ("put", "PUT Request", "PUT ${1:https://api.example.com/resource/1}\nContent-Type: application/json\n{\n  \"${2:key}\": \"${3:value}\"\n}\nHTTP ${4:200}\n", "PUT request to update resource"),
    ("patch", "PATCH Request", "PATCH ${1:https://api.example.com/resource/1}\nContent-Type: application/json\n{\n  \"${2:key}\": \"${3:value}\"\n}\nHTTP ${4:200}\n", "PATCH request for partial update"),
    ("delete", "DELETE Request", "DELETE ${1:https://api.example.com/resource/1}\nHTTP ${2:204}\n", "DELETE request"),
    // Authentication
    ("auth-basic", "Basic Auth", "[BasicAuth]\n${1:username}: ${2:password}\n", "Basic authentication section"),
    ("auth-bearer", "Bearer Token", "Authorization: Bearer {{${1:token}}}\n", "Bearer token authorization header"),
    ("auth-api-key", "API Key Header", "${1:X-API-Key}: {{${2:api_key}}}\n", "API key authorization header"),
    // GraphQL
    ("graphql", "GraphQL Query", "POST ${1:https://api.example.com/graphql}\nContent-Type: application/json\n```graphql\n{\n  ${2:query} {\n    ${3:field}\n  }\n}\n```\nHTTP 200\n", "GraphQL query request"),
    ("graphql-mutation", "GraphQL Mutation", "POST ${1:https://api.example.com/graphql}\nContent-Type: application/json\n```graphql\nmutation {\n  ${2:createItem}(input: { ${3:field}: \"${4:value}\" }) {\n    ${5:id}\n  }\n}\n```\nHTTP 200\n", "GraphQL mutation request"),
    // Captures
    ("capture-json", "Capture JSONPath", "[Captures]\n${1:variable}: jsonpath \"${2:\\$.data.id}\"\n", "Capture value using JSONPath"),
    ("capture-header", "Capture Header", "[Captures]\n${1:variable}: header \"${2:Location}\"\n", "Capture response header value"),
    ("capture-cookie", "Capture Cookie", "[Captures]\n${1:session}: cookie \"${2:session_id}\"\n", "Capture cookie value"),
    ("capture-regex", "Capture Regex", "[Captures]\n${1:variable}: body regex /${2:id=(\\\\d+)}/\n", "Capture value using regex"),
    ("capture-xpath", "Capture XPath", "[Captures]\n${1:variable}: xpath \"${2://div[@id='content']}\"\n", "Capture value using XPath"),
    // Asserts
    ("assert-status", "Assert Status", "[Asserts]\nstatus == ${1:200}\n", "Assert HTTP status code"),
    ("assert-json", "Assert JSONPath", "[Asserts]\njsonpath \"${1:\\$.success}\" == ${2:true}\n", "Assert JSON value with JSONPath"),
    ("assert-contains", "Assert Contains", "[Asserts]\nbody contains \"${1:expected text}\"\n", "Assert body contains text"),
    ("assert-header", "Assert Header", "[Asserts]\nheader \"${1:Content-Type}\" contains \"${2:application/json}\"\n", "Assert response header"),
    ("assert-duration", "Assert Duration", "[Asserts]\nduration < ${1:1000}\n", "Assert response time in milliseconds"),
    ("assert-count", "Assert Count", "[Asserts]\njsonpath \"${1:\\$.items}\" count == ${2:10}\n", "Assert array length"),
    ("assert-exists", "Assert Exists", "[Asserts]\njsonpath \"${1:\\$.id}\" exists\n", "Assert value exists"),
    ("assert-type", "Assert Type", "[Asserts]\njsonpath \"${1:\\$.id}\" isInteger\n", "Assert value type"),
    ("assert-regex", "Assert Regex Match", "[Asserts]\nbody matches /${1:^\\\\d{4\\}-\\\\d{2\\}-\\\\d{2\\}\\$}/\n", "Assert body matches regex pattern"),
    ("assert-xpath", "Assert XPath", "[Asserts]\nxpath \"${1://title}\" == \"${2:Expected Title}\"\n", "Assert HTML/XML with XPath"),
    // Options
    ("options-retry", "Retry Options", "[Options]\nretry: ${1:3}\nretry-interval: ${2:1000}\n", "Configure retry behavior"),
    ("options-timeout", "Timeout Options", "[Options]\nconnect-timeout: ${1:10}\nmax-time: ${2:30}\n", "Configure timeouts"),
    ("options-follow", "Follow Redirects", "[Options]\nlocation: true\nmax-redirs: ${1:10}\n", "Follow HTTP redirects"),
    ("options-delay", "Delay Request", "[Options]\ndelay: ${1:1000}\n", "Add delay before request"),
    // Complete examples
    ("example-api", "API Test Example", "# ${1:API Test}\nGET {{host}}/api/${2:endpoint}\nAuthorization: Bearer {{token}}\nHTTP 200\n[Asserts]\njsonpath \"$.success\" == true\n[Captures]\n${3:id}: jsonpath \"$.data.id\"\n", "Complete API test with auth, asserts, and captures"),
    ("example-login", "Login Flow", "# Login\nPOST {{host}}/auth/login\nContent-Type: application/json\n{\n  \"email\": \"{{email}}\",\n  \"password\": \"{{password}}\"\n}\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.token\"\n\n# Protected Request\nGET {{host}}/api/profile\nAuthorization: Bearer {{token}}\nHTTP 200\n", "Login and use captured token"),
];
