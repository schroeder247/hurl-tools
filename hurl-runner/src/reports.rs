//! JUnit and TAP reports for files run request by request (files with hooks).
//!
//! Hurl writes these reports itself, adding to them on each call. A file with hooks runs
//! one Hurl call per request, plus one per `hurl.run()`, and a retried request runs again,
//! so Hurl's own report would list each request, helper call and failed attempt as a test
//! of its own. Those files are left out of Hurl's reports and added here instead, one test
//! per file like Hurl, from the merged results: retries resolved, skips and hook `test()`
//! results included.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde_json::Value;

/// The report options [`add_files`] takes over from Hurl for files with hooks.
pub const OWN_REPORT_OPTIONS: [&str; 2] = ["--report-junit", "--report-tap"];

/// Removes [`OWN_REPORT_OPTIONS`] and their values from Hurl arguments.
pub fn without_own_reports(args: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
        } else if OWN_REPORT_OPTIONS.contains(&a.as_str()) {
            skip = true;
        } else {
            out.push(a);
        }
    }
    out
}

/// One file's outcome, from its result in Hurl's JSON report.
struct FileOutcome {
    name: String,
    seconds: f64,
    failures: Vec<String>,
    skipped: bool,
}

fn outcome(file: &Value) -> FileOutcome {
    let entries = file["entries"].as_array().cloned().unwrap_or_default();
    let mut failures = Vec::new();
    for e in &entries {
        for a in e["asserts"].as_array().into_iter().flatten() {
            if a["success"] == Value::Bool(false) {
                failures.push(
                    a["message"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("assert failed at line {}", a["line"])),
                );
            }
        }
    }
    if failures.is_empty() && file["success"] == Value::Bool(false) {
        failures.push("failed".into());
    }
    FileOutcome {
        name: file["filename"].as_str().unwrap_or("").to_string(),
        seconds: file["time"].as_u64().unwrap_or(0) as f64 / 1000.0,
        skipped: !entries.is_empty() && entries.iter().all(|e| e.get("skipped").is_some()),
        failures,
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Adds `files` (results from Hurl's JSON report) to the JUnit report at `path`, keeping
/// the tests already in it, as Hurl does.
pub fn add_to_junit(path: &Path, files: &[Value]) -> Result<()> {
    let mut suites = String::new();
    for f in files.iter().map(outcome) {
        let name = xml_escape(&f.name);
        let failures = usize::from(!f.failures.is_empty());
        let skipped = usize::from(f.skipped && f.failures.is_empty());
        suites.push_str(&format!(
            "<testsuite tests=\"1\" errors=\"0\" failures=\"{failures}\" skipped=\"{skipped}\"><testcase id=\"{name}\" name=\"{name}\" time=\"{:.3}\"",
            f.seconds
        ));
        if failures > 0 {
            suites.push_str(&format!(
                "><failure>{}</failure></testcase></testsuite>",
                xml_escape(&f.failures.join("\n\n"))
            ));
        } else if skipped > 0 {
            suites.push_str("><skipped /></testcase></testsuite>");
        } else {
            suites.push_str(" /></testsuite>");
        }
    }
    let existing = fs::read_to_string(path).unwrap_or_default();
    let text = match existing.rfind("</testsuites>") {
        Some(end) => format!("{}{suites}{}", &existing[..end], &existing[end..]),
        None => {
            format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><testsuites>{suites}</testsuites>")
        }
    };
    write(path, &text)
}

/// Adds `files` to the TAP report at `path`, renumbering the tests already in it.
pub fn add_to_tap(path: &Path, files: &[Value]) -> Result<()> {
    let mut tests: Vec<String> = fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (ok, rest) = if let Some(r) = l.strip_prefix("not ok ") {
                ("not ok", r)
            } else {
                ("ok", l.strip_prefix("ok ")?)
            };
            let desc = rest.split_once(' ').map(|(_, d)| d).unwrap_or("");
            Some(format!("{ok} {desc}"))
        })
        .collect();
    for f in files.iter().map(outcome) {
        let ok = if f.failures.is_empty() {
            "ok"
        } else {
            "not ok"
        };
        let skip = if f.skipped && f.failures.is_empty() {
            " # SKIP"
        } else {
            ""
        };
        tests.push(format!("{ok} - {}{skip}", f.name));
    }
    let mut text = format!("TAP version 13\n1..{}\n", tests.len());
    for (i, t) in tests.iter().enumerate() {
        let (ok, desc) = t
            .strip_prefix("not ok ")
            .map(|d| ("not ok", d))
            .or_else(|| t.strip_prefix("ok ").map(|d| ("ok", d)))
            .unwrap_or(("ok", t.as_str()));
        text.push_str(&format!("{ok} {} {desc}\n", i + 1));
    }
    write(path, &text)
}

fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    fs::write(path, text).with_context(|| format!("writing the report {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn files() -> Vec<Value> {
        vec![
            json!({"filename": "a.hurl", "success": true, "time": 1200, "entries": [
                {"asserts": [{"line": 3, "success": true}], "retries": 1}
            ]}),
            json!({"filename": "b<1>.hurl", "success": false, "time": 5, "entries": [
                {"asserts": [{"line": 4, "success": false, "message": "t.js: test 'x' failed"}]}
            ]}),
            json!({"filename": "c.hurl", "success": true, "time": 0, "entries": [
                {"asserts": [], "skipped": "offline"}
            ]}),
        ]
    }

    #[test]
    fn strips_the_reports_it_writes_itself() {
        let args = [
            "--report-junit",
            "r.xml",
            "--report-html",
            "h",
            "--report-tap",
            "t",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(without_own_reports(args), ["--report-html", "h"]);
    }

    #[test]
    fn junit_has_one_test_per_file_and_keeps_earlier_tests() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("r.xml");
        fs::write(&path, "<?xml version=\"1.0\" encoding=\"UTF-8\"?><testsuites><testsuite tests=\"1\"><testcase id=\"z.hurl\" name=\"z.hurl\" time=\"0.1\" /></testsuite></testsuites>").unwrap();
        add_to_junit(&path, &files()).unwrap();
        let xml = fs::read_to_string(&path).unwrap();
        assert_eq!(xml.matches("<testcase").count(), 4, "{xml}");
        assert!(xml.contains("name=\"a.hurl\" time=\"1.200\" />"));
        assert!(xml.contains("name=\"b&lt;1&gt;.hurl\""));
        assert!(xml.contains("<failure>t.js: test 'x' failed</failure>"));
        assert!(xml.contains("<skipped />"));
        assert!(xml.ends_with("</testsuites>"));
    }

    #[test]
    fn tap_renumbers_after_earlier_tests() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("r.tap");
        fs::write(&path, "TAP version 13\n1..1\nnot ok 1 - z.hurl\n").unwrap();
        add_to_tap(&path, &files()).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "TAP version 13\n1..4\nnot ok 1 - z.hurl\nok 2 - a.hurl\nnot ok 3 - b<1>.hurl\nok 4 - c.hurl # SKIP\n"
        );
    }
}
