//! Where a project keeps the values its runs captured, for later runs.

use std::path::{Path, PathBuf};

/// The file with the captured values of runs with `profile`, in the project at `root`:
/// `.hurl/.env.cache` without a profile, `.hurl/.env.cache.<profile>` with one. A file each,
/// so a token captured from one environment is never sent to another.
pub fn capture_file(root: &Path, profile: Option<&str>) -> PathBuf {
    root.join(".hurl").join(capture_file_name(profile))
}

/// The name of [`capture_file`]. Characters that not every file system takes are written as
/// `%XX`, so two profiles never share a file and none leaves the folder. The same rule is
/// in the VS Code extension (`captureFile`, project.ts).
pub fn capture_file_name(profile: Option<&str>) -> String {
    let mut name = String::from(".env.cache");
    let Some(profile) = profile.filter(|p| !p.is_empty()) else {
        return name;
    };
    name.push('.');
    for b in profile.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-' | b'.' => name.push(b as char),
            _ => name.push_str(&format!("%{b:02X}")),
        }
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_profile_has_its_own_file_inside_the_project() {
        let name = |p| capture_file_name(p);
        assert_eq!(name(None), ".env.cache");
        assert_eq!(name(Some("")), ".env.cache");
        assert_eq!(name(Some("dev")), ".env.cache.dev");
        assert_eq!(name(Some("staging eu")), ".env.cache.staging%20eu");
        assert_eq!(name(Some("staging_eu")), ".env.cache.staging_eu");
        assert_eq!(name(Some("a%20b")), ".env.cache.a%2520b");
        assert_eq!(name(Some("é")), ".env.cache.%C3%A9");
        let file = capture_file(Path::new("/p"), Some("../../etc/x"));
        assert_eq!(file.parent(), Some(Path::new("/p/.hurl")));
    }
}
