//! Positions and words in a line of text.

use once_cell::sync::Lazy;
use regex::Regex;

/// Byte offset in `line` of the LSP column `character` (UTF-16 code units), on a char
/// boundary and clamped to the line's end. Slicing a line with the raw column panics on
/// any line with a non-ASCII character before the cursor.
pub(crate) fn byte_col(line: &str, character: u32) -> usize {
    let mut units = 0usize;
    for (i, c) in line.char_indices() {
        if units >= character as usize {
            return i;
        }
        units += c.len_utf16();
    }
    line.len()
}

/// The LSP column (UTF-16 code units) of byte offset `byte` in `line`.
pub(crate) fn utf16_col(line: &str, byte: usize) -> u32 {
    let mut b = byte.min(line.len());
    while !line.is_char_boundary(b) {
        b -= 1;
    }
    line[..b].encode_utf16().count() as u32
}

/// Pre-compiled regex for variable references - compiled once at first use.
pub(crate) static VAR_REGEX: Lazy<Regex> =
    // Hurl: `{{ name }}`, spaces allowed, names of letters, digits, `_` and `-`.
    Lazy::new(|| Regex::new(r"\{\{\s*([\w-]+)\s*\}\}").unwrap());

/// Edit distance, for "did you mean" fixes.
pub(crate) fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(!a[i - 1].eq_ignore_ascii_case(&b[j - 1]));
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests;
