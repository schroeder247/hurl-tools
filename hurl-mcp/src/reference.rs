//! `hurl_reference`: Hurl's own language reference (queries, predicates, filters, [Options],
//! functions, sections), from the catalog generated from Hurl's docs for the LSP.

use hurl_lsp::hurl_spec::{
    FILTERS, FUNCTIONS, HURL_DOCS_VERSION, MULTILINE_TYPES, OPTIONS, PREDICATES, QUERIES, SECTIONS,
};
use serde_json::{json, Map, Value};

pub const KINDS: &[&str] = &[
    "queries",
    "predicates",
    "filters",
    "options",
    "functions",
    "sections",
    "multiline",
];

fn put(obj: &mut Map<String, Value>, key: &str, v: &str) {
    if !v.is_empty() {
        obj.insert(key.into(), Value::String(v.into()));
    }
}

/// Every entry of one kind, as (name, summary, full detail).
fn entries(kind: &str) -> Vec<(String, String, Value)> {
    match kind {
        "queries" => QUERIES
            .iter()
            .map(|q| {
                let mut o = Map::new();
                put(&mut o, "kind", "query");
                put(&mut o, "name", q.name);
                put(&mut o, "summary", q.summary);
                put(&mut o, "doc", q.doc);
                put(&mut o, "example", q.example);
                put(&mut o, "url", q.url);
                (q.name.into(), q.summary.into(), Value::Object(o))
            })
            .collect(),
        "predicates" => PREDICATES
            .iter()
            .map(|p| {
                let mut o = Map::new();
                put(&mut o, "kind", "predicate");
                put(&mut o, "name", p.name);
                put(&mut o, "summary", p.summary);
                put(&mut o, "example", p.example);
                o.insert("takesValue".into(), Value::Bool(p.takes_value));
                o.insert("negate".into(), Value::String(format!("not {}", p.name)));
                if let Some(r) = p.replaced_by {
                    put(&mut o, "replacedBy", r);
                }
                (p.name.into(), p.summary.into(), Value::Object(o))
            })
            .collect(),
        "filters" => FILTERS
            .iter()
            .map(|f| {
                let mut o = Map::new();
                put(&mut o, "kind", "filter");
                put(&mut o, "name", f.name);
                put(&mut o, "summary", f.summary);
                put(&mut o, "input", f.input);
                put(&mut o, "output", f.output);
                put(&mut o, "example", f.example);
                put(&mut o, "url", f.url);
                if let Some(r) = f.replaced_by {
                    put(&mut o, "replacedBy", r);
                }
                (f.name.into(), f.summary.into(), Value::Object(o))
            })
            .collect(),
        "options" => OPTIONS
            .iter()
            .map(|op| {
                let mut o = Map::new();
                put(&mut o, "kind", "option");
                put(&mut o, "name", op.name);
                put(&mut o, "type", &format!("{:?}", op.kind).to_lowercase());
                put(&mut o, "summary", op.summary);
                put(&mut o, "doc", op.doc);
                put(&mut o, "example", op.example);
                put(&mut o, "cli", op.cli);
                put(&mut o, "url", op.url);
                (op.name.into(), op.summary.into(), Value::Object(o))
            })
            .collect(),
        "functions" => FUNCTIONS
            .iter()
            .map(|f| {
                let mut o = Map::new();
                put(&mut o, "kind", "function");
                put(&mut o, "name", f.name);
                put(&mut o, "summary", f.summary);
                put(&mut o, "usage", &format!("{{{{{}}}}}", f.name));
                put(&mut o, "url", f.url);
                (f.name.into(), f.summary.into(), Value::Object(o))
            })
            .collect(),
        "sections" => SECTIONS
            .iter()
            .map(|s| {
                let mut o = Map::new();
                put(&mut o, "kind", "section");
                put(&mut o, "name", &format!("[{}]", s.name));
                if let Some(a) = s.alias {
                    put(&mut o, "alias", &format!("[{a}]"));
                }
                put(
                    &mut o,
                    "goesIn",
                    if s.request { "request" } else { "response" },
                );
                put(&mut o, "summary", s.summary);
                put(&mut o, "url", s.url);
                (s.name.into(), s.summary.into(), Value::Object(o))
            })
            .collect(),
        "multiline" => MULTILINE_TYPES
            .iter()
            .map(|(name, summary)| {
                let mut o = Map::new();
                put(&mut o, "kind", "multiline body");
                put(&mut o, "name", name);
                put(&mut o, "summary", summary);
                put(&mut o, "usage", &format!("```{name}\n...\n```"));
                (name.to_string(), summary.to_string(), Value::Object(o))
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn norm(s: &str) -> String {
    s.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches(':')
        .to_ascii_lowercase()
}

/// The reference for `name` (in `kind`, or in every kind), the list of a kind, or the index.
pub fn lookup(kind: Option<&str>, name: Option<&str>) -> Result<Value, String> {
    let kind = kind.map(|k| k.trim().to_ascii_lowercase());
    if let Some(k) = &kind {
        if !KINDS.contains(&k.as_str()) {
            return Err(format!(
                "unknown kind `{k}`: use one of {}",
                KINDS.join(", ")
            ));
        }
    }
    let kinds: Vec<&str> = match &kind {
        Some(k) => vec![KINDS.iter().copied().find(|x| x == k).unwrap()],
        None => KINDS.to_vec(),
    };
    match name.map(norm).filter(|n| !n.is_empty()) {
        Some(n) => {
            let mut found: Vec<Value> = Vec::new();
            for k in &kinds {
                for (entry, _, detail) in entries(k) {
                    let alias = detail.get("alias").and_then(Value::as_str).map(norm);
                    if norm(&entry) == n || alias.as_deref() == Some(n.as_str()) {
                        found.push(detail);
                    }
                }
            }
            if found.is_empty() {
                // Near names help with a typo or a guess (`jsonPath`, `has`, `timeout`).
                let mut near: Vec<String> = Vec::new();
                for k in &kinds {
                    for (entry, _, _) in entries(k) {
                        let e = norm(&entry);
                        if e.contains(&n) || n.contains(&e) && e.len() > 2 {
                            near.push(entry);
                        }
                    }
                }
                near.truncate(12);
                return Ok(json!({
                    "found": false,
                    "name": name,
                    "near": near,
                    "note": "Not a Hurl keyword. Call hurl_reference with `kind` alone to list one kind.",
                    "hurlVersion": HURL_DOCS_VERSION,
                }));
            }
            Ok(json!({ "hurlVersion": HURL_DOCS_VERSION, "found": true, "entries": found }))
        }
        None => match kind {
            Some(k) => {
                let list: Vec<Value> = entries(&k)
                    .into_iter()
                    .map(|(name, summary, _)| json!({ "name": name, "summary": summary }))
                    .collect();
                Ok(json!({ "hurlVersion": HURL_DOCS_VERSION, "kind": k, "entries": list }))
            }
            None => {
                let mut counts = Map::new();
                for k in KINDS {
                    counts.insert(k.to_string(), json!(entries(k).len()));
                }
                Ok(json!({
                    "hurlVersion": HURL_DOCS_VERSION,
                    "kinds": counts,
                    "note": "Pass `kind` to list one kind, or `name` for one keyword's syntax, doc and example.",
                }))
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_keyword_in_any_kind() {
        let v = lookup(None, Some("jsonpath")).unwrap();
        let kinds: Vec<&str> = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["kind"].as_str().unwrap())
            .collect();
        assert!(kinds.contains(&"query") && kinds.contains(&"filter"), "{v}");
    }

    #[test]
    fn sections_and_aliases_match_with_or_without_brackets() {
        for n in ["[Asserts]", "asserts", "QueryStringParams", "[FormParams]"] {
            let v = lookup(Some("sections"), Some(n)).unwrap();
            assert_eq!(v["found"], true, "{n}: {v}");
        }
    }

    #[test]
    fn options_have_type_and_cli() {
        let v = lookup(Some("options"), Some("retry:")).unwrap();
        let e = &v["entries"][0];
        assert_eq!(e["name"], "retry");
        assert!(e["cli"].as_str().unwrap().contains("--retry"), "{e}");
    }

    #[test]
    fn unknown_names_and_kinds_say_so() {
        let v = lookup(None, Some("jsonPat")).unwrap();
        assert_eq!(v["found"], false);
        assert!(
            v["near"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n == "jsonpath"),
            "{v}"
        );
        assert!(lookup(Some("verbs"), None).is_err());
    }

    #[test]
    fn index_and_lists() {
        let v = lookup(None, None).unwrap();
        assert!(v["kinds"]["filters"].as_u64().unwrap() > 20);
        let v = lookup(Some("predicates"), None).unwrap();
        assert!(v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "isUuid"));
    }
}
