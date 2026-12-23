//! Plain scripts: a hook file with no `export` runs top to bottom, with the hook's context
//! (`request`, `response`, `vars`, `test`, …) already in scope. The `# @before`, `# @after`
//! or `# @onError` line that names the file decides when it runs.
//!
//! The engine still loads ES modules, so a plain file is wrapped in an exported async
//! function. The wrapper starts on the file's first line and adds no lines, so stack
//! traces, breakpoints and the run trace keep pointing at the user's lines. `import`
//! statements cannot live inside a function: they move up to that first line, and their
//! own lines are left blank.

/// The function a wrapped plain script exports; the prelude calls it with the context.
pub const ENTRY: &str = "__hurlPlain";

/// The function inside it that holds the user's code.
const BODY: &str = "__hurlScript";

/// Names a plain script can use without declaring them: the context's fields.
pub const NAMES: &[&str] = &[
    "request",
    "response",
    "event",
    "vars",
    "secrets",
    "cookies",
    "steps",
    "project",
    "workspace",
    "hurl",
    "run",
    "profile",
    "test",
    "expect",
    "skip",
    "retry",
    "abort",
];

/// Whether `source` is a plain script: it has no `export` statement. Strings, template
/// literals and comments are skipped, so `export` inside them doesn't count.
pub fn is_plain(source: &str) -> bool {
    let src = strip_bom(source);
    let b: Vec<char> = src.chars().collect();
    let mut i = 0;
    // Brace depth inside each `${ … }` of the template literals we are in.
    let mut templates: Vec<usize> = Vec::new();
    let mut prev_sig = ' ';
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied().unwrap_or('\0');
        if c == '/' && next == '/' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && next == '*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        if c == '"' || c == '\'' {
            i += 1;
            while i < b.len() && b[i] != c && b[i] != '\n' {
                i += if b[i] == '\\' { 2 } else { 1 };
            }
            i += 1;
            prev_sig = c;
            continue;
        }
        if c == '`' || (c == '}' && templates.last() == Some(&0)) {
            // Template text, up to its end or the next `${`.
            if c == '}' {
                templates.pop();
            }
            i += 1;
            while i < b.len() && b[i] != '`' {
                if b[i] == '\\' {
                    i += 2;
                    continue;
                }
                if b[i] == '$' && b.get(i + 1) == Some(&'{') {
                    break;
                }
                i += 1;
            }
            if i < b.len() && b[i] == '$' {
                templates.push(0);
                i += 2;
            } else {
                i += 1;
            }
            prev_sig = '`';
            continue;
        }
        if let Some(depth) = templates.last_mut() {
            if c == '{' {
                *depth += 1;
            } else if c == '}' {
                *depth -= 1;
            }
        }
        if c.is_alphabetic() || c == '_' || c == '$' {
            let start = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_' || b[i] == '$') {
                i += 1;
            }
            let word: String = b[start..i].iter().collect();
            let after = b.get(i).copied().unwrap_or('\0');
            if word == "export"
                && prev_sig != '.'
                && (after.is_whitespace() || after == '{' || after == '*')
            {
                return false;
            }
            prev_sig = 'a';
            continue;
        }
        if !c.is_whitespace() {
            prev_sig = c;
        }
        i += 1;
    }
    true
}

/// `source` without a leading byte order mark, which some Windows editors write.
pub fn strip_bom(source: &str) -> &str {
    source.strip_prefix('\u{feff}').unwrap_or(source)
}

/// Whether a line starts a static `import` statement (not `import(…)` or `import.meta`).
fn starts_import(t: &str) -> bool {
    match t.strip_prefix("import") {
        Some(rest) => rest.starts_with([' ', '\t', '{', '*', '"', '\'']),
        None => false,
    }
}

/// Whether an import statement that includes this line (comment already stripped) is
/// complete: it ends with `;` or the module's quoted name, or names its module with
/// `from "…"` (then import attributes such as `with { type: "json" }` may follow).
fn ends_import(t: &str) -> bool {
    let t = t.trim_end();
    if t.ends_with(';') || t.ends_with('"') || t.ends_with('\'') {
        return true;
    }
    t.find("from").is_some_and(|at| {
        let rest = t[at + 4..].trim_start();
        rest.starts_with('"') || rest.starts_with('\'')
    })
}

/// `t` without a trailing `// comment` (one outside quotes).
fn strip_line_comment(t: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut prev = ' ';
    for (i, c) in t.char_indices() {
        match quote {
            Some(q) if c == q && prev != '\\' => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' || c == '`' => quote = Some(c),
            None if c == '/' && prev == '/' => return t[..i - 1].trim_end(),
            None => {}
        }
        prev = c;
    }
    t
}

/// Wraps a plain script as a module exporting [`ENTRY`], on the same line numbers.
pub fn wrap(source: &str) -> String {
    let source = strip_bom(source);
    let mut imports: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut body: Vec<&str> = Vec::new();
    for line in source.lines() {
        let t = line.trim();
        if !current.is_empty() || starts_import(t) {
            let code = strip_line_comment(t);
            current.push(code);
            body.push("");
            if ends_import(code) {
                // Joined on one line, each statement needs its own semicolon.
                let stmt = current.join(" ");
                let stmt = stmt.trim_end_matches(';');
                imports.push(format!("{stmt};"));
                current.clear();
            }
        } else {
            body.push(line);
        }
    }
    if !current.is_empty() {
        imports.push(current.join(" "));
    }
    if body.is_empty() {
        body.push("");
    }
    let mut out = String::with_capacity(source.len() + 256);
    if !imports.is_empty() {
        out.push_str(&imports.join(" "));
        out.push(' ');
    }
    // The user's code is a function of its own inside the one that unpacks the context,
    // so it may declare names of its own (with var, let, const or function), even ones
    // that shadow the context's, and `return` ends the script. It is called after the
    // code: with a statement of ours before it, a breakpoint on the first line would stop
    // there, and a step from it would run the whole script.
    out.push_str(&format!(
        "export function {ENTRY}({{ {} }}) {{ async function {BODY}() {{ ",
        NAMES.join(", ")
    ));
    out.push_str(&body.join("\n"));
    out.push_str(&format!("\n}} return {BODY}(); }}\n"));
    out
}

/// [`wrap`], plus an inline source map back to the file as written, so debuggers show and
/// set breakpoints in the user's own file, and stack traces give its columns.
pub fn wrap_with_map(source: &str, url: &str) -> String {
    let mut out = wrap(source);
    let prefix = out.lines().next().map(str::len).unwrap_or(0)
        - strip_bom(source)
            .lines()
            .next()
            .map(str::len)
            .unwrap_or(0)
            .min(out.len());
    let lines = strip_bom(source).lines().count().max(1);
    // Line 1: the wrapper maps to the start of the file, and the user's code after it too.
    let mut mappings = format!("AAAA,{}AAA", vlq(prefix as i64));
    for _ in 1..lines {
        // Each next line starts at column 0 of the next source line.
        mappings.push_str(";AACA");
    }
    let map = serde_json::json!({
        "version": 3,
        "sources": [url],
        "sourcesContent": [source],
        "names": [],
        "mappings": mappings,
    });
    out.push_str("//# sourceMappingURL=data:application/json;base64,");
    out.push_str(&base64(map.to_string().as_bytes()));
    out.push('\n');
    out
}

/// One source map Base64 VLQ number.
fn vlq(n: i64) -> String {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut v = if n < 0 { ((-n) << 1) | 1 } else { n << 1 } as u64;
    let mut out = String::new();
    loop {
        let mut digit = (v & 31) as u8;
        v >>= 5;
        if v > 0 {
            digit |= 32;
        }
        out.push(DIGITS[digit as usize] as char);
        if v == 0 {
            return out;
        }
    }
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// A hook error without the engine's own stack frames (the wrapper, the prelude and the
/// generated entry module), which mean nothing to the script's author.
pub fn clean_error(text: &str) -> String {
    // `at __hurlScript (file:///x.js:2:3)` is the script's own code: `at file:///x.js:2:3`.
    let own = |l: &str| -> Option<String> {
        let (indent, frame) = l.split_once("at ")?;
        let place = frame
            .trim_start_matches("async ")
            .strip_prefix(BODY)?
            .strip_prefix(" (")?
            .strip_suffix(')')?;
        indent
            .trim()
            .is_empty()
            .then(|| format!("{indent}at {place}"))
    };
    text.lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("at ")
                && (t.contains("hurl:prelude")
                    || t.contains("__hurl_hook__.js")
                    || t.contains(ENTRY)
                    || t.contains("<anonymous>")))
        })
        .map(|l| own(l).unwrap_or_else(|| l.to_string()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A hint for a script error that comes from mixing up the two styles, or from a name
/// this phase doesn't have. `phase` is `before`, `after` or `onError`; `file` is the
/// script's file name as it appears in stack traces.
pub fn explain(source: &str, phase: &str, error: &str, file: &str) -> Option<String> {
    if !is_plain(source) {
        let name = error
            .split("ReferenceError: ")
            .nth(1)?
            .split(" is not defined")
            .next()?;
        if !NAMES.contains(&name) {
            return None;
        }
        return Some(format!(
            "{file} has exports, so it is a module script and `{name}` comes from the function's argument: export function {phase}({{ {name} }}). Or remove the exports to write a plain script, where `{name}` is already in scope"
        ));
    }
    // The script's own line that failed: `…/file.js:12:5` in the stack.
    let marker = format!("{file}:");
    let line_no: usize = error.match_indices(&marker).find_map(|(at, _)| {
        let rest = &error[at + marker.len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse().ok()
    })?;
    let line = strip_bom(source).lines().nth(line_no.checked_sub(1)?)?;
    let uses = |name: &str| {
        line.match_indices(name).any(|(at, _)| {
            let before = line[..at].chars().next_back();
            let after = line[at + name.len()..].chars().next();
            !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$' || c == '.')
                && !after.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$')
        })
    };
    if !error.contains("undefined") {
        return None;
    }
    if phase == "before" && uses("response") {
        return Some(
            "`response` is only set in @after and @onError scripts; this one runs @before the request is sent".into(),
        );
    }
    if phase != "onError" && uses("event") {
        return Some(format!(
            "`event` is only set in @onError scripts; this one runs @{phase}"
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_plain_scripts_from_modules() {
        assert!(is_plain("vars.set(\"a\", 1);\n"));
        assert!(is_plain(
            "// export function before() {}\nvars.set(\"a\", 1);"
        ));
        assert!(is_plain(
            "/*\nexport function before() {}\n*/\nvars.set(\"a\", 1);"
        ));
        assert!(is_plain("const exported = 1;\nexports_list();"));
        assert!(!is_plain("export function before() {}"));
        assert!(!is_plain("  export async function after(ctx) {}"));
        assert!(!is_plain("export default { before() {} };"));
        assert!(!is_plain("function before() {}\nexport { before };"));
        assert!(!is_plain("export * from \"./x.js\";"));
        assert!(!is_plain("const a = 1; export { a };"));
        assert!(!is_plain("\u{feff}export function before() {}"));
        assert!(is_plain(
            "const s = `\nexport stuff ${`export ${1}`}\n`;\nvars.set(\"s\", s);"
        ));
        assert!(is_plain(
            "const s = \"export x\"; const o = { export: 1 }; o.export;"
        ));
        assert!(is_plain(
            "const s = `a ${ { b: 1 }.b } export `; // export x\n/* export y */"
        ));
    }

    #[test]
    fn explains_mixed_up_styles_and_missing_names() {
        let hint = explain(
            "export function before() {\n  vars.set(\"a\", 1);\n}",
            "before",
            "ReferenceError: vars is not defined\n    at before (file:///p/.hurl/scripts/a.js:2:3)",
            "a.js",
        )
        .unwrap();
        assert!(hint.contains("export function before({ vars })"), "{hint}");
        assert!(explain(
            "export function before() { x; }",
            "before",
            "ReferenceError: x is not defined",
            "a.js"
        )
        .is_none());
        let src = "const a = 1;\nconst s = response.status;\n";
        let err = "TypeError: Cannot read properties of undefined (reading 'status')\n    at file:///p/.hurl/scripts/b.js:2:20";
        assert!(explain(src, "before", err, "b.js")
            .unwrap()
            .contains("only set in @after"));
        assert!(explain(src, "after", err, "b.js").is_none());
        let src = "const k = event.kind;";
        let err = "TypeError: Cannot read properties of undefined (reading 'kind')\n    at file:///p/.hurl/scripts/c.js:1:250";
        assert!(explain(src, "after", err, "c.js")
            .unwrap()
            .contains("only set in @onError"));
        assert!(explain(
            "const myresponse = x.y;",
            "before",
            "TypeError: undefined\n at d.js:1:1",
            "d.js"
        )
        .is_none());
    }

    #[test]
    fn encodes_source_maps_and_cleans_errors() {
        assert_eq!(vlq(0), "A");
        assert_eq!(vlq(1), "C");
        assert_eq!(vlq(16), "gB");
        assert_eq!(vlq(200), "wM");
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        let out = wrap_with_map("a();\nb();\n", "file:///s/x.js");
        let last = out.lines().last().unwrap();
        assert!(last.starts_with("//# sourceMappingURL=data:application/json;base64,"));
        assert_eq!(out.lines().count(), 4, "code lines, closing line, map");
        let err = "TypeError: x\n    at __hurlScript (file:///s/x.js:2:3)\n    at __hurlPlain (file:///s/x.js:3:3)\n    at globalThis.__hurlInvoke (hurl:prelude:1:1)\n    at file:///s/__hurl_hook__.js:2:44";
        assert_eq!(clean_error(err), "TypeError: x\n    at file:///s/x.js:2:3");
    }

    #[test]
    fn keeps_the_lines_where_they_were() {
        let src = "const a = 1;\nvars.set(\"a\", a);\n\ntest(\"x\", () => {});";
        let out = wrap(src);
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].starts_with("export function __hurlPlain({ request,"));
        assert!(lines[0].ends_with("{ const a = 1;"));
        assert_eq!(lines[1], "vars.set(\"a\", a);");
        assert_eq!(lines[3], "test(\"x\", () => {});");
        assert_eq!(lines[4], "} return __hurlScript(); }");
    }

    #[test]
    fn moves_imports_to_the_first_line() {
        let src = "// sign requests\nimport { sign } from \"./util.js\";\nimport {\n  a,\n  b\n} from './ab.js'; // two\nimport \"./side.js\"\nconst x = import.meta.url;\nconst y = await import(\"./lazy.js\");";
        let out = wrap(src);
        let lines: Vec<&str> = out.lines().collect();
        assert!(
            lines[0].starts_with(
                "import { sign } from \"./util.js\"; import { a, b } from './ab.js'; import \"./side.js\"; export"
            ),
            "{}",
            lines[0]
        );
        assert!(lines[0].ends_with("// sign requests"));
        assert_eq!(&lines[1..6], &["", "", "", "", ""]);
        assert_eq!(lines[6], "");
        assert_eq!(lines[7], "const x = import.meta.url;");
        assert_eq!(lines[8], "const y = await import(\"./lazy.js\");");
    }
}
