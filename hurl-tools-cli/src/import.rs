//! `hurl-tools import curl`: cURL command lines to Hurl requests ([`curl::to_hurl`]).

use std::io::Read;
use std::path::Path;

use crate::curl;

/// `hurl-tools import curl [FILE]`: reads FILE (or stdin for `-` or none), prints Hurl.
pub fn run(file: Option<&Path>) -> anyhow::Result<()> {
    let mut text = String::new();
    match file {
        Some(p) if p != Path::new("-") => text = std::fs::read_to_string(p)?,
        _ => {
            std::io::stdin().read_to_string(&mut text)?;
        }
    }
    match curl::to_hurl(&text) {
        Ok(hurl) => {
            print!("{hurl}");
            Ok(())
        }
        Err(e) => anyhow::bail!("{e}"),
    }
}
