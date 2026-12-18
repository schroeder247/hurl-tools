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

/// Names a plain script can use without declaring them: the context's fields.
const NAMES: &[&str] = &[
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

/// Whether `source` is a plain script: no line starts with an `export` statement.
pub fn is_plain(source: &str) -> bool {
    let mut in_comment = false;
    for line in source.lines() {
        let t = line.trim_start();
        if in_comment {
            if t.contains("*/") {
                in_comment = false;
            }
            continue;
        }
        if t.starts_with("/*") {
            in_comment = !t.contains("*/");
            continue;
        }
        if let Some(rest) = t.strip_prefix("export") {
            if rest.is_empty() || rest.starts_with([' ', '\t', '{', '*']) {
                return false;
            }
        }
    }
    true
}

/// Whether a line starts a static `import` statement (not `import(…)` or `import.meta`).
fn starts_import(t: &str) -> bool {
    match t.strip_prefix("import") {
        Some(rest) => rest.starts_with([' ', '\t', '{', '*', '"', '\'']),
        None => false,
    }
}

/// Whether an import statement that includes this line is complete: it ends with the
/// module's quoted name (`… from "./x.js";` or `import "./x.js";`).
fn ends_import(t: &str) -> bool {
    let t = t.split("//").next().unwrap_or(t).trim_end();
    let t = t.strip_suffix(';').unwrap_or(t).trim_end();
    t.ends_with('"') || t.ends_with('\'')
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
    // The user's code sits in its own block, so it may declare names of its own, even
    // ones that shadow the context's.
    out.push_str(&format!(
        "export async function {ENTRY}(__hurlCtx) {{ const {{ {} }} = __hurlCtx; {{ ",
        NAMES.join(", ")
    ));
    out.push_str(&body.join("\n"));
    out.push_str("\n} }\n");
    out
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
    }

    #[test]
    fn keeps_the_lines_where_they_were() {
        let src = "const a = 1;\nvars.set(\"a\", a);\n\ntest(\"x\", () => {});";
        let out = wrap(src);
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].starts_with("export async function __hurlPlain(__hurlCtx)"));
        assert!(lines[0].ends_with("{ const a = 1;"));
        assert_eq!(lines[1], "vars.set(\"a\", a);");
        assert_eq!(lines[3], "test(\"x\", () => {});");
        assert_eq!(lines[4], "} }");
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
