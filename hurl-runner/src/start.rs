//! What a run starts with from the runs before it: captured values, cookies and the last
//! result of each request.
//!
//! A run of a folder or of the whole project starts without any of it, so it passes or fails
//! as it would on a CI machine or a fresh clone, however often it ran before. A run of files
//! or requests that someone names continues from what is saved, so one login serves every
//! request sent after it. Both save what they leave.

use chrono::{DateTime, Utc};
use hurl_project::profile_files::{capture_file, cookie_jar};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// Says that the run is of a folder or a whole project although its files are named one by
/// one, as the editors and [`crate::run_per_project`] do. An absolute path is a private folder
/// that the runs of one such run share, when each file has a process of its own: the first
/// starts with nothing, and each passes its values to the next through it.
pub const WHOLE_RUN_ENV: &str = "HURL_TOOLS_WHOLE_RUN";

/// Whether a run, or the run it is a part of, is of a folder or a whole project.
pub fn is_part_of_whole_run() -> bool {
    std::env::var_os(WHOLE_RUN_ENV).is_some_and(|v| !v.is_empty())
}

/// Where a run finds what earlier runs left.
#[derive(Debug, Clone, Default)]
pub struct Start {
    /// The captured values to start with.
    pub captures: Option<PathBuf>,
    /// The cookies to start with.
    pub jar: Option<PathBuf>,
    /// Results from before this don't count. None: the project's saved state counts.
    pub since: Option<DateTime<Utc>>,
}

impl Start {
    /// From what the project has saved. `captures` is the run's own file for them.
    pub fn saved(root: &Path, profile: Option<&str>, captures: &Path) -> Self {
        Self {
            captures: Some(captures.to_path_buf()),
            jar: Some(cookie_jar(root, profile)),
            since: None,
        }
    }

    /// From nothing, or from what the other processes of the same run have left so far.
    pub fn fresh(root: &Path, profile: Option<&str>) -> Self {
        let shared = std::env::var_os(WHOLE_RUN_ENV)
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute() && dir.is_dir());
        Self::fresh_in(root, profile, shared.as_deref())
    }

    fn fresh_in(root: &Path, profile: Option<&str>, shared: Option<&Path>) -> Self {
        let now = Utc::now();
        let Some(dir) = shared else {
            return Self {
                since: Some(now),
                ..Self::default()
            };
        };
        // Each project keeps its values to itself, here too.
        let mut id = DefaultHasher::new();
        root.hash(&mut id);
        let own = dir.join(format!("{:016x}", id.finish()));
        let started = dir.join("started");
        let since = fs::read_to_string(&started)
            .ok()
            .and_then(|text| time(&text))
            .unwrap_or_else(|| {
                let _ = fs::write(&started, now.to_rfc3339());
                now
            });
        Self {
            captures: Some(capture_file(&own, profile)),
            jar: Some(cookie_jar(&own, profile)),
            since: Some(since),
        }
    }

    /// Whether the run leaves the project's saved values out.
    pub fn is_fresh(&self) -> bool {
        self.since.is_some()
    }

    /// Whether a result of a request that started at `at` counts.
    pub fn counts(since: Option<DateTime<Utc>>, at: Option<&str>) -> bool {
        since.is_none_or(|since| at.and_then(time).is_some_and(|at| at >= since))
    }
}

fn time(text: &str) -> Option<DateTime<Utc>> {
    let at = DateTime::parse_from_rfc3339(text.trim()).ok()?;
    Some(at.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processes_of_one_run_share_a_start_and_projects_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let start = |root: &str| Start::fresh_in(Path::new(root), None, Some(dir.path()));
        let (a, again, b) = (start("/a"), start("/a"), start("/b"));
        assert_eq!(a.captures, again.captures);
        assert_eq!(a.since, again.since);
        assert_ne!(a.captures, b.captures);
        assert_ne!(a.jar, b.jar);
    }

    #[test]
    fn only_results_of_the_run_itself_count_in_a_fresh_one() {
        let since = time("2026-12-23T10:00:00Z");
        assert!(Start::counts(since, Some("2026-12-23T10:00:00.5Z")));
        assert!(!Start::counts(since, Some("2026-12-23T09:59:59Z")));
        assert!(!Start::counts(since, None));
        assert!(Start::counts(None, None));
    }
}
