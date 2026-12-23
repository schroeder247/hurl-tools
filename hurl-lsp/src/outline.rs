//! The outline and the folds of a file.

use hurl_project::requests::{begun_request_lines as request_starts, outside_bodies};
use tower_lsp::lsp_types::*;

/// Folding: each request (with its response), each section (`[Asserts]`, …) and each
/// response, for editors without their own (Neovim's `vim.lsp.foldexpr`).
pub(crate) fn folding_ranges(content: &str) -> Vec<FoldingRange> {
    let lines: Vec<&str> = content.lines().collect();
    // Requests: from their method line to the line before the next request's comments.
    let starts = request_starts(&lines);
    let outside = outside_bodies(&lines);
    let last_content = |from: usize, to: usize| -> usize {
        // The last line before `to` that isn't blank or a comment, not before `from`.
        let mut e = to;
        while e > from {
            let t = lines[e - 1].trim();
            if t.is_empty() || t.starts_with('#') {
                e -= 1;
            } else {
                break;
            }
        }
        e.saturating_sub(1).max(from)
    };
    let fold = |start: usize, end: usize| FoldingRange {
        start_line: start as u32,
        end_line: end as u32,
        kind: Some(FoldingRangeKind::Region),
        ..Default::default()
    };
    let mut out = Vec::new();
    for (k, &start) in starts.iter().enumerate() {
        let limit = starts.get(k + 1).copied().unwrap_or(lines.len());
        let end = last_content(start, limit);
        if end > start {
            out.push(fold(start, end));
        }
        // Sections and the response inside the request.
        let mut marks: Vec<usize> = (start + 1..=end)
            .filter(|&i| {
                let t = lines[i].trim();
                outside[i]
                    && ((t.starts_with('[') && t.ends_with(']') && t.len() > 2)
                        || t.starts_with("HTTP ")
                        || t.starts_with("HTTP/"))
            })
            .collect();
        marks.push(end + 1);
        for w in marks.windows(2) {
            let (s, e) = (w[0], last_content(w[0], w[1]));
            if e > s {
                out.push(fold(s, e));
            }
        }
        if let Some(&response) = marks
            .iter()
            .find(|&&i| i <= end && lines[i].trim_start().starts_with("HTTP"))
        {
            if end > response {
                out.push(fold(response, end));
            }
        }
    }
    out
}

/// One symbol per request: its range runs from the method line to the last non-blank line
/// before the next request, and its selection range is the method line. The selection is
/// always inside the range, as VS Code requires.
pub(crate) fn document_symbols(content: &str) -> Vec<DocumentSymbol> {
    let lines: Vec<&str> = content.lines().collect();
    let width = |l: usize| lines.get(l).map_or(0, |s| s.encode_utf16().count() as u32);
    let starts = request_starts(&lines);
    starts
        .iter()
        .enumerate()
        .map(|(k, &start)| {
            let next = starts.get(k + 1).copied().unwrap_or(lines.len());
            let mut end = next.saturating_sub(1).max(start);
            while end > start && lines[end].trim().is_empty() {
                end -= 1;
            }
            let trimmed = lines[start].trim();
            let method = trimmed.split_whitespace().next().unwrap_or("").to_string();
            #[allow(deprecated)]
            DocumentSymbol {
                name: trimmed.to_string(),
                detail: Some(method),
                kind: SymbolKind::FUNCTION,
                tags: None,
                deprecated: None,
                range: Range {
                    start: Position::new(start as u32, 0),
                    end: Position::new(end as u32, width(end)),
                },
                selection_range: Range {
                    start: Position::new(start as u32, 0),
                    end: Position::new(start as u32, width(start)),
                },
                children: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
