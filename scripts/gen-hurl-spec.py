#!/usr/bin/env python3
"""Generate hurl-lsp/src/hurl_spec.rs: the Hurl language catalog the LSP completes and
documents (queries, predicates, filters, [Options], functions, sections).

Names and value kinds follow the hurl_core AST of the pinned Hurl release. The text comes
from that release's documentation (docs/*.md, Apache-2.0, the source of hurl.dev).

    git clone --depth 1 --branch 8.1.0 https://github.com/Orange-OpenSource/hurl /tmp/hurl
    python3 scripts/gen-hurl-spec.py /tmp/hurl

`cargo test -p hurl-lsp spec_` then checks every entry against the hurl_core parser.
"""
import os
import re
import subprocess
import sys

SRC = sys.argv[1] if len(sys.argv) > 1 else "/tmp/hurl"
DOCS = os.path.join(SRC, "docs")
OUT = os.path.join(os.path.dirname(__file__), "..", "hurl-lsp", "src", "hurl_spec.rs")
SITE = "https://hurl.dev/docs/"


def read(name):
    with open(os.path.join(DOCS, name), encoding="utf-8") as f:
        return f.read()


def version():
    with open(os.path.join(SRC, "packages", "hurl", "Cargo.toml"), encoding="utf-8") as f:
        return re.search(r'^version = "([^"]+)"', f.read(), re.M).group(1)


def clean(md):
    """Markdown from the Hurl docs to plain hover markdown: no HTML, no reference links."""
    md = re.sub(r"<br\s*/?>", "\n", md)
    md = re.sub(r"</?[A-Za-z][^>]*>", "", md)  # tags, not a bare `<`
    md = md.replace("&lt;", "<").replace("&gt;", ">").replace("&#124;", "|").replace("&amp;", "&")
    md = re.sub(r"\[([^\]]+)\]\((?:[^)]*)\)", r"\1", md)  # [x](url) -> x
    md = re.sub(r"\[([^\]]+)\]\[[^\]]*\]", r"\1", md)  # [x][ref] -> x
    md = re.sub(r"(?<!`)\[(`?[^\]`]+`?)\](?!\()", r"\1", md)  # [x] -> x
    md = md.replace("__", "**")
    md = re.sub(r"[ \t]+\n", "\n", md)
    md = re.sub(r"\n{3,}", "\n\n", md)
    return md.strip()


def anchor(title):
    a = title.strip().lower()
    a = re.sub(r"[^a-z0-9 _-]", "", a)
    return re.sub(r"\s+", "-", a)


def sections(md, level="###"):
    """{title: body} for each heading of that level (body stops at the next heading of any level)."""
    out = {}
    parts = re.split(r"^(#{2,5}) (.+)$", md, flags=re.M)
    for i in range(1, len(parts), 3):
        if parts[i] == level:
            out[parts[i + 1].strip()] = parts[i + 2]
    return out


def prose_and_example(body, max_paras=3):
    """Paragraphs before the first code block, and the first ```hurl block."""
    body = re.sub(r"^\[[^\]]+\]:.*$", "", body, flags=re.M)  # link definitions
    body = re.sub(r"<div.*?</div>\s*</div>", "", body, flags=re.S)
    head = body.split("```")[0]
    paras = [p.strip() for p in re.split(r"\n\s*\n", head) if p.strip()]
    paras = [p for p in paras if not p.startswith("|")][:max_paras]
    while paras and paras[-1].endswith(":"):  # "Let's say we want to check this response:"
        paras.pop()
    m = re.search(r"```hurl\n(.*?)```", body, re.S)
    example = m.group(1).rstrip() if m else ""
    return clean("\n\n".join(paras)), example


# Comments of the sample in request.md that only make sense beside its values.
OPTION_WORDING = {
    "header": "Add a header to this request",
    "variable": "Define a variable for this request and the next ones",
}


def rs(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n") + '"'


# ---------------------------------------------------------------------------------------------
# Queries: name, snippet (LSP snippet syntax), doc section title in asserting-response.md

QUERIES = [
    ("status", "status", "Status assert", "HTTP status code of the response."),
    ("version", "version", "Version assert", "HTTP version of the response (\"1.0\", \"1.1\", \"2\" or \"3\")."),
    ("url", "url", "URL assert", "Final URL of the request (after redirections)."),
    ("ip", "ip", "IP address assert", "IP address of the last connection."),
    ("header", 'header "${1:Content-Type}"', "Header assert", "Value of a response header."),
    ("cookie", 'cookie "${1:name}"', "Cookie assert", "A response cookie, or one of its attributes with `cookie \"name[Attribute]\"`."),
    ("body", "body", "Body assert", "Response body decoded as text."),
    ("bytes", "bytes", "Bytes assert", "Response body as bytes (after Content-Encoding decompression)."),
    ("rawbytes", "rawbytes", "RawBytes assert", "Response body as received, without decompression."),
    ("xpath", 'xpath "${1:string(//title)}"', "XPath assert", "XPath expression evaluated on an XML/HTML body."),
    ("jsonpath", 'jsonpath "\\$.${1:path}"', "JSONPath assert", "JSONPath expression evaluated on a JSON body."),
    ("regex", 'regex /${1:(\\\\d+)}/', "Regex assert", "First capture group of a regex on the body text."),
    ("variable", 'variable "${1:name}"', "Variable assert", "Value of a variable."),
    ("duration", "duration", "Duration assert", "Response time in milliseconds."),
    ("sha256", "sha256", "SHA-256 assert", "SHA-256 hash of the body bytes."),
    ("md5", "md5", "MD5 assert", "MD5 hash of the body bytes."),
    ("certificate", 'certificate "${1|Subject,Issuer,Start-Date,Expire-Date,Serial-Number,Subject-Alt-Name,Value|}"',
     "SSL certificate assert", "An attribute of the server's SSL certificate."),
    ("redirects", "redirects", "Redirects assert", "The list of redirections followed (with `location: true`)."),
]

# Predicates: name, takes a value?, snippet
PREDICATE_ARGS = {
    "==": True, "!=": True, ">": True, ">=": True, "<": True, "<=": True,
    "startsWith": True, "endsWith": True, "contains": True, "includes": True, "matches": True,
}
PREDICATE_SNIPPETS = {
    "startsWith": 'startsWith "$1"', "endsWith": 'endsWith "$1"', "contains": 'contains "$1"',
    "includes": 'includes "$1"', "matches": 'matches "$1"',
}
EXTRA_PREDICATES = {
    # In the 8.1 parser (and the grammar) but missing from the predicate table of the docs.
    "isCollection": ("Query returns a collection (list or object).", 'jsonpath "$.books" isCollection'),
    "isDate": ("Query returns a date (from `toDate`, or a certificate date).", 'certificate "Expire-Date" isDate'),
}
DEPRECATED_PREDICATES = {
    # Older names the 8.1 parser still accepts (Hurl warns when it runs them).
    "includes": ("contains", 'jsonpath "$.nums" includes 1'),
}

# Filters: name -> snippet with arguments
FILTER_SNIPPETS = {
    "charsetDecode": 'charsetDecode "${1:iso-8859-1}"',
    "dateFormat": 'dateFormat "${1:%a, %d %b %Y}"',
    "jsonpath": 'jsonpath "\\$.${1:path}"',
    "nth": "nth ${1:0}",
    "regex": 'regex /${1:(\\\\d+)}/',
    "replace": 'replace "${1:old}" "${2:new}"',
    "replaceRegex": 'replaceRegex /${1:pattern}/ "${2:new}"',
    "split": 'split "${1:,}"',
    "toDate": 'toDate "${1:%Y-%m-%dT%H:%M:%S%.fZ}"',
    "urlQueryParam": 'urlQueryParam "${1:name}"',
    "xpath": 'xpath "${1:string(//title)}"',
}
DEPRECATED_FILTERS = {
    # Older names the 8.1 parser still accepts.
    "decode": ("charsetDecode", 'decode "${1:iso-8859-1}"', "bytes", "string"),
    "format": ("dateFormat", 'format "${1:%a, %d %b %Y}"', "date", "string"),
}

# [Options]: name -> (value kind, CLI anchor in manual.md)
# kinds: bool, duration, integer, count, string, file, variable, verbosity, tls
OPTIONS = {
    "aws-sigv4": ("string", "aws-sigv4"), "cacert": ("file", "cacert"), "cert": ("file", "cert"),
    "compressed": ("bool", "compressed"), "connect-to": ("string", "connect-to"),
    "connect-timeout": ("duration", "connect-timeout"), "delay": ("duration", "delay"),
    "digest": ("bool", "digest"), "fail-with-body": ("bool", "fail-with-body"),
    "header": ("string", "header"), "http1.0": ("bool", "http10"), "http1.1": ("bool", "http11"),
    "http2": ("bool", "http2"), "http2-prior-knowledge": ("bool", "http2-prior-knowledge"),
    "http3": ("bool", "http3"), "insecure": ("bool", "insecure"), "ipv4": ("bool", "ipv4"),
    "ipv6": ("bool", "ipv6"), "key": ("file", "key"), "limit-rate": ("integer", "limit-rate"),
    "location": ("bool", "location"), "location-trusted": ("bool", "location-trusted"),
    "max-redirs": ("count", "max-redirs"), "max-time": ("duration", "max-time"),
    "negotiate": ("bool", "negotiate"), "netrc": ("bool", "netrc"), "netrc-file": ("file", "netrc-file"),
    "netrc-optional": ("bool", "netrc-optional"), "no-header": ("string", "no-header"),
    "no-jsonpath-coercion": ("bool", "no-jsonpath-coercion"), "ntlm": ("bool", "ntlm"),
    "output": ("file", "output"), "path-as-is": ("bool", "path-as-is"),
    "pinnedpubkey": ("string", "pinnedpubkey"), "proxy": ("string", "proxy"),
    "repeat": ("count", "repeat"), "resolve": ("string", "resolve"), "retry": ("count", "retry"),
    "retry-interval": ("duration", "retry-interval"), "skip": ("bool", None),
    "tls-max": ("tls", "tls-max"), "tls-min": ("tls", "tls-min"), "unix-socket": ("file", "unix-socket"),
    "user": ("string", "user"), "variable": ("variable", "variable"),
    "verbose": ("bool", "verbose"),
    "verbosity": ("verbosity", "verbosity"), "very-verbose": ("bool", "very-verbose"),
}

# Options the request.md example leaves out. (`variables-file` is in the grammar but the 8.1
# parser rejects it, so it is not offered.)
OPTION_FALLBACKS = {
    "connect-to": ("connect to a different host and port", "connect-to: example.com:443:127.0.0.1:8443"),
}

SECTIONS = [
    # name, alias, request?, doc page, anchor, description
    ("Query", "QueryStringParams", True, "request.html", "query-parameters",
     "Query string parameters, one `name: value` per line, URL-encoded by Hurl."),
    ("Form", "FormParams", True, "request.html", "form-parameters",
     "Form fields sent as `application/x-www-form-urlencoded`, one `name: value` per line."),
    ("Multipart", "MultipartFormData", True, "request.html", "multipart-form-data",
     "Multipart form data: `name: value` fields and `name: file,path; [content-type]` files."),
    ("Cookies", None, True, "request.html", "cookies",
     "Request cookies, one `name: value` per line (added to the cookie storage)."),
    ("BasicAuth", None, True, "request.html", "basic-authentication",
     "Basic authentication: one `user: password` line, sent as an `Authorization` header."),
    ("Options", None, True, "request.html", "options",
     "Options for this request only (like the command line options). `variable` also applies to the next requests."),
    ("Captures", None, False, "capturing-response.html", "captures",
     "Values extracted from the response into variables: `name: query [filters] [redact]`."),
    ("Asserts", None, False, "asserting-response.html", "asserts",
     "Checks on the response: `query [filters] predicate [value]`."),
]

MULTILINE = [
    ("json", "JSON text, templated (unlike a raw JSON body, a variable can be any text)."),
    ("xml", "XML text, templated."),
    ("graphql", "A GraphQL query (Hurl sends a JSON `{\"query\": ...}` body); an optional `variables {}` block follows it."),
    ("base64", "Base64-encoded bytes."),
    ("hex", "Hex-encoded bytes."),
    ("raw", "Text sent as is: no templating, no escapes."),
]


def main():
    ver = version()
    ar = read("asserting-response.md")
    ar_sec = sections(ar)
    queries = []
    for name, snippet, title, short in QUERIES:
        doc, example = prose_and_example(ar_sec[title])
        queries.append((name, snippet, short, doc, example, SITE + "asserting-response.html#" + anchor(title)))

    # Predicates from the table in asserting-response.md
    table = ar.split("### Predicates", 1)[1].split("\n\n\n", 1)[0]
    predicates = []
    seen = set()
    for row in table.splitlines():
        m = re.match(r"\|\s*__`([^`]+)`__\s*\|(.*?)\|(.*?)\|", row)
        if not m:
            continue
        name, desc, ex = m.group(1), clean(m.group(2)), clean(m.group(3))
        ex = "\n".join(x.strip().strip("`") for x in ex.splitlines() if x.strip())
        snippet = PREDICATE_SNIPPETS.get(name, name + (" $1" if PREDICATE_ARGS.get(name) else ""))
        predicates.append((name, snippet, desc, ex, bool(PREDICATE_ARGS.get(name)), None))
        seen.add(name)
    for name, (desc, ex) in EXTRA_PREDICATES.items():
        if name not in seen:
            snippet = PREDICATE_SNIPPETS.get(name, name + (" $1" if PREDICATE_ARGS.get(name) else ""))
            predicates.append((name, snippet, desc, ex, bool(PREDICATE_ARGS.get(name)), None))
    for name, (new, ex) in DEPRECATED_PREDICATES.items():
        if name not in seen:
            predicates.append((name, PREDICATE_SNIPPETS[name], f"Deprecated: use `{new}`.", ex,
                               bool(PREDICATE_ARGS.get(name)), new))

    # Filters
    fl = read("filters.md")
    fl_sec = sections(fl)
    filters = []
    for row in fl.split("## Description", 1)[1].splitlines():
        m = re.match(r"\|\s*\[(\w+)\]\(#\w+\)\s*\|(.*?)(?<!\\)\|(.*?)(?<!\\)\|(.*?)(?<!\\)\|", row)
        if not m:
            continue
        name = m.group(1)
        desc = clean(m.group(2))
        inp, out = clean(m.group(3)).replace("\\|", "or").replace("|", "or"), clean(m.group(4))
        title = next(t for t in fl_sec if t.strip() == name)
        _, example = prose_and_example(fl_sec[title])
        filters.append((name, FILTER_SNIPPETS.get(name, name), desc, inp, out, example,
                        SITE + "filters.html#" + name.lower(), None))
    for name, (new, snippet, inp, out) in DEPRECATED_FILTERS.items():
        filters.append((name, snippet, f"Deprecated: use `{new}`.", inp, out, "",
                        SITE + "filters.html#" + new.lower(), new))

    # [Options]: one-line comments from request.md, details from manual.md
    rq = read("request.md")
    block = re.search(r"\[Options\]\n(.*?)```", rq.split("### Options", 1)[1], re.S).group(1)
    comments, examples = {}, {}
    for line in block.splitlines():
        m = re.match(r"([a-z0-9.\-]+):\s*(.*?)\s*#\s*(.*)$", line)
        if m and m.group(1) not in comments:
            comments[m.group(1)] = m.group(3).strip()
            examples[m.group(1)] = f"{m.group(1)}: {m.group(2)}"
    man = read("manual.md")
    rows = {}
    for row in man.splitlines():
        m = re.match(r'\|\s*<a href="#([a-z0-9.\-]+)" id="[^"]+"><code>(.*?)</code></a>\s*\|(.*?)\|', row)
        if m:
            rows[m.group(1)] = (clean(m.group(2)), m.group(3))
    options = []
    for name, (comment, example) in OPTION_FALLBACKS.items():
        comments.setdefault(name, comment)
        examples.setdefault(name, example)
    comments.pop("variables-file", None)
    comments.update(OPTION_WORDING)
    missing = sorted(set(comments) ^ set(OPTIONS))
    if missing:
        sys.exit(f"[Options] list differs from request.md: {missing}")
    for name, (kind, cli) in OPTIONS.items():
        short = comments[name]
        short = short[0].upper() + short[1:]
        if cli and cli in rows:
            flag, desc = rows[cli]
            desc = re.split(r"<br><br>Environment variables:", desc)[0]
            desc = re.split(r"<br><br>This is a cli-only option", desc)[0]
            doc = clean(desc)
            # "1.0       Use down to TLSv1.0." value tables -> a list.
            doc = re.sub(r"(?m)^(\S+) {2,}(\S.*)$", r"- `\1`: \2", doc)
            url = SITE + "manual.html#" + cli
        else:
            flag, doc, url = "", short + ".", SITE + "request.html#options"
        options.append((name, kind, short, doc, examples[name], flag, url))

    # Functions
    tp = read("templates.md")
    functions = []
    for row in tp.split("## Functions", 1)[1].splitlines():
        m = re.match(r"\|\s*`(\w+)`\s*\|(.*?)\|", row)
        if m:
            functions.append((m.group(1), clean(m.group(2))))

    with open(OUT, "w", encoding="utf-8") as f:
        w = f.write
        w(f"// @generated by scripts/gen-hurl-spec.py from the Hurl {ver} docs (Apache-2.0,\n")
        w("// https://github.com/Orange-OpenSource/hurl/tree/master/docs). Do not edit by hand.\n\n")
        w("use crate::spec::*;\n\n")
        w("#[cfg_attr(not(test), allow(dead_code))]\n")
        w(f"pub const HURL_DOCS_VERSION: &str = {rs(ver)};\n\n")
        w("pub const QUERIES: &[QuerySpec] = &[\n")
        for n, s, short, doc, ex, url in queries:
            w(f"    QuerySpec {{ name: {rs(n)}, snippet: {rs(s)}, summary: {rs(short)}, doc: {rs(doc)}, example: {rs(ex)}, url: {rs(url)} }},\n")
        w("];\n\npub const PREDICATES: &[PredicateSpec] = &[\n")
        for n, s, desc, ex, arg, dep in predicates:
            dep_rs = f"Some({rs(dep)})" if dep else "None"
            w(f"    PredicateSpec {{ name: {rs(n)}, snippet: {rs(s)}, summary: {rs(desc)}, example: {rs(ex)}, takes_value: {str(arg).lower()}, replaced_by: {dep_rs} }},\n")
        w("];\n\npub const FILTERS: &[FilterSpec] = &[\n")
        for n, s, desc, inp, out, ex, url, dep in filters:
            dep_rs = f"Some({rs(dep)})" if dep else "None"
            w(f"    FilterSpec {{ name: {rs(n)}, snippet: {rs(s)}, summary: {rs(desc)}, input: {rs(inp)}, output: {rs(out)}, example: {rs(ex)}, url: {rs(url)}, replaced_by: {dep_rs} }},\n")
        w("];\n\npub const OPTIONS: &[OptionSpec] = &[\n")
        for n, kind, short, doc, ex, flag, url in options:
            w(f"    OptionSpec {{ name: {rs(n)}, kind: OptionKind::{kind.capitalize()}, summary: {rs(short)}, doc: {rs(doc)}, example: {rs(ex)}, cli: {rs(flag)}, url: {rs(url)} }},\n")
        w("];\n\npub const FUNCTIONS: &[FunctionSpec] = &[\n")
        for n, desc in functions:
            w(f"    FunctionSpec {{ name: {rs(n)}, summary: {rs(desc)}, url: {rs(SITE + 'templates.html#functions')} }},\n")
        w("];\n\npub const SECTIONS: &[SectionSpec] = &[\n")
        for n, alias, req, page, anc, desc in SECTIONS:
            alias_rs = f"Some({rs(alias)})" if alias else "None"
            w(f"    SectionSpec {{ name: {rs(n)}, alias: {alias_rs}, request: {str(req).lower()}, summary: {rs(desc)}, url: {rs(SITE + page + '#' + anc)} }},\n")
        w("];\n\npub const MULTILINE_TYPES: &[(&str, &str)] = &[\n")
        for n, desc in MULTILINE:
            w(f"    ({rs(n)}, {rs(desc)}),\n")
        w("];\n")
    subprocess.run(["rustfmt", "--edition", "2021", OUT], check=True)
    print(f"wrote {OUT}: {len(queries)} queries, {len(predicates)} predicates, {len(filters)} filters, "
          f"{len(options)} options, {len(functions)} functions (Hurl {ver})")


if __name__ == "__main__":
    main()
