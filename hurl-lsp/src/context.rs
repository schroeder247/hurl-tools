//! What the cursor is in: a URL, a header, a section, a body.

use crate::text::byte_col;
use hurl_project::requests::{begins_request, begun_request_lines as request_starts, METHODS};
use once_cell::sync::Lazy;
use regex::Regex;
use tower_lsp::lsp_types::*;

/// The line that starts the request that `line` is in, itself included.
pub(crate) fn request_start_above(lines: &[&str], line: usize) -> Option<usize> {
    request_starts(lines).into_iter().rfind(|&s| s <= line)
}

/// 1-based index of the request that contains 0-based `line` in `content`.
pub(crate) fn entry_index_at(content: &str, line: u32) -> Option<u32> {
    let lines: Vec<&str> = content.lines().collect();
    let above = |start: &usize| *start as u32 <= line;
    let index = request_starts(&lines).into_iter().filter(above).count();
    (index > 0).then_some(index as u32)
}

/// Determine where we are in the document structure
/// Check if body has already started in the current request (between method line and HTTP response)
/// Returns (body_started, body_type) where body_type indicates what kind of body
fn has_body_started(lines: &[&str], from_line: usize) -> (bool, Option<&'static str>) {
    // Scan backwards from current line to find request line
    // Track if we've seen body content
    let request = from_line
        .checked_sub(1)
        .and_then(|above| request_start_above(lines, above));
    for i in (0..from_line).rev() {
        let line = lines.get(i).copied().unwrap_or("");
        let trimmed = line.trim();

        // Skip empty lines and comments
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        // Stop at HTTP response - we're past the request
        if trimmed.starts_with("HTTP") {
            return (false, None);
        }

        // Stop at request line - no body before this
        if request == Some(i) {
            return (false, None);
        }

        // Check for body starts
        if trimmed.starts_with('{') && !trimmed.starts_with("{{") {
            return (true, Some("json"));
        }
        if trimmed.starts_with('<') {
            return (true, Some("xml"));
        }
        if trimmed.starts_with('`') {
            return (true, Some("raw"));
        }
        if trimmed.starts_with("file,")
            || trimmed.starts_with("base64,")
            || trimmed.starts_with("hex,")
        {
            return (true, Some("file"));
        }

        // Section headers in request context are valid before body
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            continue;
        }

        // Anything else (headers, section content) - keep scanning
    }

    (false, None)
}

pub(crate) fn get_document_context(lines: &[&str], from_line: usize) -> DocumentContext {
    // Handle empty file
    if lines.is_empty() {
        return DocumentContext::BetweenEntries;
    }

    let mut in_section: Option<String> = None;
    let mut crossed_empty_line = false;

    // Clamp from_line to valid range (lines() doesn't include trailing empty lines)
    let max_line = lines.len() - 1;
    let start_line = from_line.min(max_line);

    // A blank line after a block's content may start a new request, but the first line
    // under a section header (`[Asserts]` just typed) belongs to that section.
    let current_line = lines.get(start_line).map(|l| l.trim()).unwrap_or("");
    let header_above = (0..start_line)
        .rev()
        .map(|i| lines[i].trim())
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .is_some_and(|l| l.starts_with('[') && l.ends_with(']'));
    if current_line.is_empty() && !(header_above && from_line <= max_line) {
        crossed_empty_line = true;
    }

    let request = request_start_above(lines, start_line);
    for i in (0..=start_line).rev() {
        let line = lines[i].trim();

        // Track empty lines - they can indicate block boundaries
        if line.is_empty() || line.starts_with('#') {
            if i < start_line {
                crossed_empty_line = true;
            }
            continue;
        }

        // Check for section
        if line.starts_with('[') && line.ends_with(']') {
            // If we crossed an empty line and found a response section,
            // we're starting a new block
            if crossed_empty_line && (line == "[Asserts]" || line == "[Captures]") {
                return DocumentContext::BetweenEntries;
            }
            if in_section.is_none() {
                in_section = Some(line.to_string());
            }
            // Keep looking back to find request/response context
            continue;
        }

        // Check for HTTP response line
        if line.starts_with("HTTP") {
            // If we crossed an empty line after HTTP response, new block starts
            if crossed_empty_line && in_section.is_none() {
                return DocumentContext::BetweenEntries;
            }
            if let Some(section) = in_section {
                return DocumentContext::InSection(section);
            }
            return DocumentContext::AfterResponseLine;
        }

        // Check for HTTP method (request line)
        if request == Some(i) {
            if let Some(section) = in_section {
                return DocumentContext::InSection(section);
            }
            return DocumentContext::AfterRequestLine;
        }

        // Any other non-empty line means we're still in some context
        // (could be a header, body content, etc.)
    }

    // At the start of file or between entries
    DocumentContext::BetweenEntries
}

fn is_after_query(text: &str) -> bool {
    let query_keywords = [
        "status",
        "version",
        "url",
        "header",
        "cookie",
        "body",
        "bytes",
        "rawbytes",
        "xpath",
        "jsonpath",
        "regex",
        "variable",
        "duration",
        "sha256",
        "md5",
        "certificate",
        "ip",
        "redirects",
    ];
    for keyword in query_keywords {
        if text.starts_with(keyword) && text.len() > keyword.len() {
            return true;
        }
    }
    false
}

/// Check if cursor is inside a JSON object body (not array, not a variable `{{`)
pub(crate) fn is_in_json_body(lines: &[&str], current_line: usize) -> bool {
    // Track nesting with a stack: '{' for object, '[' for array
    // We scan forward from the start to accurately track nesting
    let mut stack: Vec<char> = Vec::new();
    let requests = request_starts(lines);

    for i in 0..=current_line {
        let line = lines.get(i).copied().unwrap_or("");
        let trimmed = line.trim();

        // Skip comments
        if trimmed.starts_with('#') {
            continue;
        }

        // If we hit a section (but not inside JSON), HTTP method, or response, reset
        if stack.is_empty() {
            if trimmed.starts_with("HTTP") {
                continue;
            }
            if requests.binary_search(&i).is_ok() {
                continue;
            }
            // Section headers like [Options] - but only if we're not in JSON
            if trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.contains('"') {
                continue;
            }
        }

        // Parse the line character by character
        // Vec<char> needed for indexed lookahead (e.g., chars[j+1])
        let chars: Vec<char> = line.chars().collect();
        let mut j = 0;
        while j < chars.len() {
            // Skip variable syntax {{...}}
            if j + 1 < chars.len() && chars[j] == '{' && chars[j + 1] == '{' {
                j += 2;
                while j + 1 < chars.len() && !(chars[j] == '}' && chars[j + 1] == '}') {
                    j += 1;
                }
                j += 2;
                continue;
            }
            // Skip strings
            if chars[j] == '"' {
                j += 1;
                while j < chars.len() && chars[j] != '"' {
                    if chars[j] == '\\' && j + 1 < chars.len() {
                        j += 1;
                    }
                    j += 1;
                }
                j += 1;
                continue;
            }

            if chars[j] == '{' {
                stack.push('{');
            } else if chars[j] == '[' {
                stack.push('[');
            } else if chars[j] == '}' {
                if stack.last() == Some(&'{') {
                    stack.pop();
                }
            } else if chars[j] == ']' && stack.last() == Some(&'[') {
                stack.pop();
            }
            j += 1;
        }
    }

    // We're in a JSON object if the innermost container is a brace
    stack.last() == Some(&'{')
}

/// Find JSON property keys already defined in the current body
/// Scans backward from cursor to the opening `{` to find `"key":` patterns
pub(crate) fn find_defined_json_keys(lines: &[&str], current_line: usize) -> Vec<String> {
    static KEY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"^\s*"([^"]+)"\s*:"#).unwrap());

    let mut keys = Vec::new();
    let mut brace_depth: i32 = 0;

    for i in (0..current_line).rev() {
        let line = lines.get(i).copied().unwrap_or("");
        let trimmed = line.trim();

        // Track brace depth to stay in the top-level object
        // Scanning backwards: '{' means we're leaving a nesting level (decreasing depth),
        // '}' means entering one (increasing depth)
        for ch in trimmed.chars() {
            match ch {
                '{' => brace_depth -= 1,
                '}' => brace_depth += 1,
                _ => {}
            }
        }

        // We've gone past the opening brace
        if brace_depth < 0 {
            break;
        }

        // Only extract keys at the top level (brace_depth == 0)
        if brace_depth == 0 {
            if let Some(caps) = KEY_RE.captures(trimmed) {
                if let Some(m) = caps.get(1) {
                    keys.push(m.as_str().to_string());
                }
            }
        }
    }
    // And after the cursor, to the object's closing brace (keys written further down).
    let mut depth: i32 = 0;
    for line in lines.iter().skip(current_line + 1) {
        let trimmed = line.trim();
        if trimmed == "```" || begins_request(trimmed) || trimmed.starts_with("HTTP") {
            break;
        }
        if depth == 0 {
            if let Some(m) = KEY_RE.captures(trimmed).and_then(|c| c.get(1)) {
                keys.push(m.as_str().to_string());
            }
        }
        for ch in trimmed.chars() {
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
        }
        if depth < 0 {
            break;
        }
    }
    keys
}

/// Regex for matching JSON property keys: `"key":`
pub(crate) static JSON_PROP_KEY_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#""([^"]+)"\s*:"#).unwrap());

/// Extract the JSON property key name when the cursor is on a `"key":` pattern.
/// Returns `(key_name, start_col, end_col)` of the quoted key span, or `None`.
pub(crate) fn get_json_property_key_at_position(
    line: &str,
    col: usize,
) -> Option<(String, usize, usize)> {
    for m in JSON_PROP_KEY_RE.find_iter(line) {
        let start = m.start();
        // end_col is the position after the closing quote (before the colon/whitespace)
        // The match includes `"key" :`, we want just the `"key"` part
        if start >= line.len() {
            return None;
        }
        let caps = JSON_PROP_KEY_RE.captures(&line[start..])?;
        let key_match = caps.get(0)?;
        let key_name_match = caps.get(1)?;
        // The key span in the original line: from opening quote to closing quote (inclusive)
        let key_end = start + key_name_match.end() + 1; // +1 for closing quote
        if col >= start && col <= key_end {
            return Some((key_name_match.as_str().to_string(), start, key_end));
        }
        // Also check full match range for cursor positions on the colon
        let full_end = start + key_match.end();
        if col >= start && col < full_end {
            return Some((key_name_match.as_str().to_string(), start, key_end));
        }
    }
    None
}

/// The method and URL of the request that `current_line` is in. A request whose URL isn't
/// typed yet doesn't count: the one above it does.
pub(crate) fn current_request<'a>(
    lines: &[&'a str],
    current_line: usize,
) -> Option<(&'a str, &'a str)> {
    let above = lines.get(..=current_line.min(lines.len().checked_sub(1)?))?;
    let starts = request_starts(above);
    starts.into_iter().rev().find_map(|i| {
        let (method, url) = lines[i].trim().split_once([' ', '\t'])?;
        Some((method, url.trim())).filter(|(_, url)| !url.is_empty())
    })
}

/// The URL of the request that `current_line` is in.
pub(crate) fn find_current_entry_url(lines: &[&str], current_line: usize) -> Option<String> {
    current_request(lines, current_line).map(|(_, url)| url.to_string())
}

/// The method of the request that `current_line` is in.
pub(crate) fn find_current_entry_method(lines: &[&str], current_line: usize) -> Option<String> {
    current_request(lines, current_line).map(|(method, _)| method.to_string())
}

/// The name typed so far of a `{{variable}}` that is still open before the cursor.
fn open_variable(before: &str) -> Option<&str> {
    let name = before[before.rfind("{{")? + 2..].trim_start();
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        .then_some(name)
}

pub(crate) fn get_completion_context(content: &str, position: Position) -> CompletionContext {
    let lines: Vec<&str> = content.lines().collect();
    let line_num = position.line as usize;

    let current_line = lines.get(line_num).copied().unwrap_or("");
    let col = byte_col(current_line, position.character);
    let text_before_cursor = &current_line[..col];
    let trimmed = text_before_cursor.trim();

    // Check for HTTP response line - user typing "HTTP" or "HTTP " or "HTTP/1.1 "
    if trimmed.starts_with("HTTP") {
        // After "HTTP " or "HTTP/x.x " -> show status codes
        if text_before_cursor.trim_start().contains(' ') {
            return CompletionContext::HttpStatus;
        }
        // Full "HTTP" or "HTTP/" -> show versions
        return CompletionContext::HttpVersion;
    }

    // Inside a variable of the URL only variables fit (`GET {{ho`).
    if open_variable(text_before_cursor).is_some_and(|name| !name.is_empty())
        && !trimmed.starts_with("{{")
    {
        return CompletionContext::VariableAfterDoubleBrace;
    }

    // Check for URL completion after HTTP method (e.g., "GET", "GET ", "POST {{host}}")
    let trimmed_upper = trimmed.to_uppercase();
    for method in METHODS {
        if trimmed_upper.starts_with(method) {
            let after_method = &trimmed[method.len()..];
            // Trigger if: exactly the method, or method followed by space/content
            if after_method.is_empty() || after_method.starts_with(' ') {
                return CompletionContext::MethodUrl;
            }
        }
    }

    // File body completion (after file,). base64, and hex, take inline bytes, not paths.
    if text_before_cursor.ends_with("file,")
        || (text_before_cursor.contains("file,") && !text_before_cursor.contains(';'))
    {
        return CompletionContext::FileBody;
    }
    if (text_before_cursor.contains("base64,") || text_before_cursor.contains("hex,"))
        && !text_before_cursor.contains(';')
    {
        return CompletionContext::InlineBytes;
    }

    // A half-typed variable, as in `{{to` or `{{to|}}`.
    if open_variable(text_before_cursor).is_some() && !trimmed.starts_with("{{") {
        return CompletionContext::VariableAfterDoubleBrace;
    }

    // {{ at line start is not valid Hurl syntax - suppress completions
    if trimmed.starts_with("{{") {
        return CompletionContext::General;
    }
    // Variable completion - {{ inline always means variable/template syntax
    if text_before_cursor.ends_with("{{") {
        return CompletionContext::VariableAfterDoubleBrace;
    }
    // Single { NOT at line start = variable start
    if text_before_cursor.ends_with('{') && !trimmed.starts_with('{') {
        return CompletionContext::VariableAfterSingleBrace;
    }

    // Determine document context first - we need this to validate body positions
    let doc_context = get_document_context(&lines, line_num);
    let (body_started, body_type) = has_body_started(&lines, line_num);

    // Body type detection at line start - ONLY valid after request line, before body
    // Hurl grammar: METHOD URL \n [headers] \n [body] \n HTTP status
    if trimmed.starts_with('{') && !trimmed.starts_with("{{") {
        // Just typed `{` at line start - offer schema snippets
        if trimmed == "{"
            && matches!(doc_context, DocumentContext::AfterRequestLine)
            && !body_started
        {
            return CompletionContext::JsonBodyStart;
        }
        // Check if this is inside an existing JSON body or starting a new one
        if body_started && body_type == Some("json") {
            return CompletionContext::JsonBody;
        }
        // Starting new JSON body - only valid if after request and no body yet
        if matches!(doc_context, DocumentContext::AfterRequestLine) && !body_started {
            return CompletionContext::JsonBody;
        }
        // Invalid position - but still show JSON completions if user is typing
        if is_in_json_body(&lines, line_num) {
            return CompletionContext::JsonBody;
        }
    }

    if trimmed.starts_with('<') {
        // Just typed `<` at line start - offer XML body
        if trimmed == "<"
            && matches!(doc_context, DocumentContext::AfterRequestLine)
            && !body_started
        {
            return CompletionContext::XmlBodyStart;
        }
        // Starting XML body - only valid if after request and no body yet
        if matches!(doc_context, DocumentContext::AfterRequestLine) && !body_started {
            return CompletionContext::XmlBody;
        }
    }

    if trimmed.starts_with('`') {
        // Starting raw string body - only valid if after request and no body yet
        if matches!(doc_context, DocumentContext::AfterRequestLine) && !body_started {
            return CompletionContext::RawStringBody;
        }
    }

    // Section completion - [ at line start
    if text_before_cursor.ends_with('[') && !trimmed.starts_with('[') {
        return CompletionContext::Section;
    }
    if trimmed == "[" {
        return CompletionContext::Section;
    }
    // `[Qu` (with or without the auto-closed `]` after the cursor): still a section name.
    if let Some(name) = trimmed.strip_prefix('[') {
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphabetic()) {
            return CompletionContext::Section;
        }
    }

    // Empty line or just starting to type
    if trimmed.is_empty() {
        return match doc_context {
            DocumentContext::AfterRequestLine => {
                // Only show AfterRequest (headers + body options) if body hasn't started
                if body_started {
                    if is_in_json_body(&lines, line_num) {
                        CompletionContext::JsonBody
                    } else {
                        CompletionContext::General // After body, nothing useful to suggest
                    }
                } else {
                    CompletionContext::AfterRequest
                }
            }
            // Response sections ([Asserts], [Captures]...) or a new request.
            DocumentContext::AfterResponseLine => CompletionContext::AfterResponse,
            DocumentContext::InSection(ref s) => match s.as_str() {
                "[Asserts]" => CompletionContext::InAsserts,
                "[Captures]" => CompletionContext::InCaptures,
                "[Options]" => CompletionContext::InOptions,
                "[Query]" | "[QueryStringParams]" => CompletionContext::InQueryParams,
                "[Form]" | "[FormParams]" => CompletionContext::InFormParams,
                "[Multipart]" | "[MultipartFormData]" => CompletionContext::InMultipart,
                "[BasicAuth]" => CompletionContext::InBasicAuth,
                "[Cookies]" => CompletionContext::InCookies,
                _ => CompletionContext::LineStart,
            },
            DocumentContext::BetweenEntries => CompletionContext::LineStart,
        };
    }

    // Check for query/assert context (inside [Asserts] after a query keyword)
    if let DocumentContext::InSection(ref s) = doc_context {
        if s == "[Asserts]" {
            if is_after_query(trimmed) {
                return CompletionContext::AfterQuery;
            }
            return CompletionContext::InAsserts;
        }
        if s == "[Captures]" {
            return CompletionContext::InCaptures;
        }
        if s == "[Options]" {
            return CompletionContext::InOptions;
        }
    }

    // Inside JSON body - check nesting
    if is_in_json_body(&lines, line_num) {
        return CompletionContext::JsonBody;
    }

    // Check for header value context - only if body hasn't started
    if !body_started {
        if let Some(colon_pos) = text_before_cursor.find(':') {
            let before_colon = text_before_cursor[..colon_pos].trim();
            let header_lower = before_colon.to_lowercase();

            // Only process if it looks like a header (not a section, URL, or option)
            if !before_colon.is_empty()
                && !before_colon.starts_with('[')
                && !before_colon.contains(' ')
                && !before_colon.contains('/')
            {
                return match header_lower.as_str() {
                    "content-type" | "accept" => CompletionContext::ContentTypeValue,
                    "accept-encoding" | "content-encoding" => {
                        CompletionContext::AcceptEncodingValue
                    }
                    "cache-control" => CompletionContext::CacheControlValue,
                    "authorization" => CompletionContext::AuthorizationValue,
                    "connection" => CompletionContext::ConnectionValue,
                    "accept-language" => CompletionContext::AcceptLanguageValue,
                    "content-disposition" => CompletionContext::ContentDispositionValue,
                    _ => CompletionContext::General, // Unknown header - just variables
                };
            }
        }
    }

    // Cookie attribute context
    if trimmed.contains("cookie \"") && text_before_cursor.ends_with('[') {
        return CompletionContext::CookieAttribute;
    }

    // Certificate attribute context
    if trimmed.starts_with("certificate ") && !trimmed.contains('"') {
        return CompletionContext::CertificateAttribute;
    }

    // After request line - show headers only if body hasn't started
    if let DocumentContext::AfterRequestLine = doc_context {
        if !body_started {
            return CompletionContext::InHeaders;
        }
    }

    // After response line with some text typed - could be starting new request
    if let DocumentContext::AfterResponseLine = doc_context {
        // User is typing something - check if it looks like a method or HTTP
        let upper = trimmed.to_uppercase();
        if upper.starts_with("HTTP") || "HTTP".starts_with(&upper) {
            return CompletionContext::LineStart;
        }
        for method in METHODS {
            if method.starts_with(&upper) || upper.starts_with(method) {
                return CompletionContext::LineStart;
            }
        }
    }

    // Between entries (start of file or after complete request/response)
    if let DocumentContext::BetweenEntries = doc_context {
        // User is typing something - check if it looks like a method or HTTP
        let upper = trimmed.to_uppercase();
        if upper.starts_with("HTTP") || "HTTP".starts_with(&upper) {
            return CompletionContext::LineStart;
        }
        for method in METHODS {
            if method.starts_with(&upper) || upper.starts_with(method) {
                return CompletionContext::LineStart;
            }
        }
    }

    // Default to general (variables)
    CompletionContext::General
}

/// Where we are in the document structure
#[derive(Debug)]
pub(crate) enum DocumentContext {
    AfterRequestLine,  // After GET/POST/etc, before HTTP response
    AfterResponseLine, // After HTTP 200, before sections or new entry
    InSection(String), // Inside a section like [Asserts]
    BetweenEntries,    // Between complete request/response blocks
}

#[derive(Debug)]
pub(crate) enum CompletionContext {
    LineStart,                // Start of line, between entries - show methods, snippets
    MethodUrl,                // After HTTP method - show URLs, endpoints, url-like variables
    Section,                  // After [ - show section names
    HttpVersion,              // Typing HTTP - show versions
    HttpStatus,               // After HTTP version - show status codes
    AfterRequest,             // Empty line after request - show headers, request sections
    AfterResponse,            // Empty line after HTTP response - show response sections
    InAsserts,                // Inside [Asserts] - show queries, predicates, filters
    InCaptures,               // Inside [Captures] - show queries, filters
    InOptions,                // Inside [Options] - show options
    InHeaders,                // In request headers area - show common headers
    InQueryParams,            // Inside [Query] - show variables
    InFormParams,             // Inside [Form] - show variables
    InMultipart,              // Inside [Multipart] - show file syntax
    InBasicAuth,              // Inside [BasicAuth] - show username/password
    InCookies,                // Inside [Cookies] - show cookie syntax
    ContentTypeValue,         // After Content-Type: or Accept: - show MIME types
    AcceptEncodingValue,      // After Accept-Encoding: - show encodings
    CacheControlValue,        // After Cache-Control: - show cache directives
    AuthorizationValue,       // After Authorization: - show auth schemes
    ConnectionValue,          // After Connection: - show connection options
    AcceptLanguageValue,      // After Accept-Language: - show language codes
    ContentDispositionValue,  // After Content-Disposition: - show disposition types
    CookieAttribute,          // After cookie "name"[ - show attributes
    CertificateAttribute,     // After certificate - show attributes
    AfterQuery,               // After a query keyword - show predicates, filters
    VariableAfterSingleBrace, // After { - show variables
    VariableAfterDoubleBrace, // After {{ - show variables
    FileBody,                 // After file, - show file paths
    InlineBytes,              // After base64, or hex, - inline bytes, nothing to complete
    JsonBody,                 // In JSON body - show JSON structure
    JsonBodyStart,            // Just typed `{` - offer full schema snippet
    XmlBody,                  // In XML body - show XML structure
    XmlBodyStart,             // Just typed `<` - offer XML body snippet
    RawStringBody,            // In raw string body (backticks)
    General,                  // General context - show variables
}

#[cfg(test)]
pub(crate) mod tests;
