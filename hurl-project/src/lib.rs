//! What the files of a Hurl project mean, in one place: the runner, the debugger, the
//! language server, the MCP server and the CLI all read a project through this crate, so
//! they can't disagree on which value a variable has or where a request starts.
//!
//! - [`levels`]: the workspace and project folders (`.hurl/`) a file belongs to, and
//!   their merged settings.
//! - [`variables`]: the order in which a variable's definitions win.
//! - [`dotenv`]: how `.env` files are read. [`jsonc`]: how `settings.json` is read.
//! - [`profile_files`]: where captured values and cookies are kept.
//! - [`requests`]: which lines of a `.hurl` file start a request.
//! - [`results`]: the last result of each request, in `.hurl/cache/`.

pub mod dotenv;
pub mod jsonc;
pub mod levels;
pub mod profile_files;
pub mod requests;
pub mod results;
pub mod variables;

use std::path::Path;

/// Whether `dir` is a project folder: it has `.hurl/` and is not itself inside one. A file
/// kept in `.hurl/` (the scratch file in `.hurl/cache/`) belongs to the project above, even
/// once its results were cached in a `.hurl/cache/.hurl/` of their own.
pub fn is_project_dir(dir: &Path) -> bool {
    dir.join(".hurl").is_dir() && !dir.components().any(|c| c.as_os_str() == ".hurl")
}
