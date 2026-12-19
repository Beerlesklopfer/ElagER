// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Build identity (version, git commit, branch, build time), set by build.rs.

use serde_json::{json, Value};

/// Version from Cargo.toml plus ELAGER_VERSION_SUFFIX of the build (e.g. "+git5.abc1234").
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), env!("ELAGER_VERSION_SUFFIX"));
/// Short commit hash, empty when built without git.
pub const GIT_HASH: &str = env!("ELAGER_GIT_HASH");
pub const GIT_BRANCH: &str = env!("ELAGER_GIT_BRANCH");
/// Built with uncommitted changes to tracked files.
pub const GIT_DIRTY: bool = !env!("ELAGER_GIT_DIRTY").is_empty();
/// Commit date (ISO 8601), empty without git.
pub const GIT_DATE: &str = env!("ELAGER_GIT_DATE");
/// Build time (ISO 8601 UTC).
pub const BUILD_TIME: &str = env!("ELAGER_BUILD_TIME");

/// Commit hash with "-dirty" when built with uncommitted changes, "" without git.
pub fn commit() -> String {
    match (GIT_HASH.is_empty(), GIT_DIRTY) {
        (true, _) => String::new(),
        (false, true) => format!("{GIT_HASH}-dirty"),
        (false, false) => GIT_HASH.to_string(),
    }
}

/// One line: "0.1.0 (a1b2c3d4e5, development, gebaut 2026-12-09T10:00:00Z)".
pub fn long() -> String {
    let mut parts = Vec::new();
    let c = commit();
    if !c.is_empty() {
        parts.push(c);
    }
    if !GIT_BRANCH.is_empty() {
        parts.push(GIT_BRANCH.to_string());
    }
    if !BUILD_TIME.is_empty() {
        parts.push(format!("gebaut {BUILD_TIME}"));
    }
    if parts.is_empty() { VERSION.to_string() } else { format!("{VERSION} ({})", parts.join(", ")) }
}

/// For clap's `--version`.
pub fn long_static() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(long)
}

pub fn json() -> Value {
    json!({
        "version": VERSION,
        "git_hash": GIT_HASH,
        "git_branch": GIT_BRANCH,
        "git_dirty": GIT_DIRTY,
        "git_date": GIT_DATE,
        "build_time": BUILD_TIME,
        "long": long(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_names_version() {
        let l = super::long();
        assert!(l.starts_with(super::VERSION));
        if !super::GIT_HASH.is_empty() {
            assert!(l.contains(super::GIT_HASH));
        }
    }
}
