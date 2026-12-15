// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

use std::path::Path;
use std::process::Command;

// The GUI (frontend/dist) is embedded at compile time. Vite gives every build new
// file names, so cargo does not always notice a changed GUI; watching the folder
// makes `cargo build` re-embed it whenever `npm run build` has run.
//
// Build identity: git commit, branch, uncommitted changes and build time end up
// in the program (ELAGER_GIT_*, ELAGER_BUILD_TIME), so a running ElageR can say
// which state it was built from. Builds without git (source tarball) may set
// ELAGER_GIT_HASH / ELAGER_GIT_BRANCH in the environment instead.
fn main() {
    println!("cargo:rerun-if-changed=frontend/dist");
    // a new commit, checkout or edit must refresh the identity; reference/ is
    // compiled in (include_str!), Cargo.lock decides the dependencies
    for p in ["src", "reference", "Cargo.toml", "Cargo.lock"] {
        println!("cargo:rerun-if-changed={p}");
    }
    println!("cargo:rerun-if-env-changed=ELAGER_GIT_HASH");
    println!("cargo:rerun-if-env-changed=ELAGER_GIT_BRANCH");
    println!("cargo:rerun-if-env-changed=ELAGER_VERSION_SUFFIX");

    let from_env = std::env::var("ELAGER_GIT_HASH").ok().filter(|s| !s.is_empty());
    // only our own repository: an unpacked source tree inside another checkout
    // must not report that checkout's commit
    let own = from_env.is_none() && own_repo();
    if own {
        // HEAD lives in the (worktree's) git dir, branch refs in the common dir.
        // Only existing files: cargo treats a missing one as always changed.
        if let (Some(dir), Some(common)) = (git(&["rev-parse", "--git-dir"]), git(&["rev-parse", "--git-common-dir"])) {
            let mut watch = vec![format!("{dir}/HEAD"), format!("{common}/packed-refs")];
            if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
                watch.push(format!("{common}/{r}"));
            }
            for w in watch.iter().filter(|w| Path::new(w).exists()) {
                println!("cargo:rerun-if-changed={w}");
            }
        }
    }

    let hash = from_env.clone().or_else(|| own.then(|| git(&["rev-parse", "--short=10", "HEAD"])).flatten());
    let branch = std::env::var("ELAGER_GIT_BRANCH")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| own.then(|| git(&["rev-parse", "--abbrev-ref", "HEAD"])).flatten())
        .filter(|b| b != "HEAD");
    // committed state only: the GUI build output (frontend/dist) is not tracked
    let dirty = own && git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
    let date = if own { git(&["log", "-1", "--format=%cI"]) } else { None };
    if hash.is_none() {
        println!("cargo:warning=ElageR: kein Git-Commit gefunden – das Programm meldet keinen Hash (ELAGER_GIT_HASH setzen)");
    }
    let built = utc_now();

    println!("cargo:rustc-env=ELAGER_GIT_HASH={}", hash.unwrap_or_default());
    println!("cargo:rustc-env=ELAGER_GIT_BRANCH={}", branch.unwrap_or_default());
    println!("cargo:rustc-env=ELAGER_GIT_DIRTY={}", if dirty { "1" } else { "" });
    println!("cargo:rustc-env=ELAGER_GIT_DATE={}", date.unwrap_or_default());
    println!("cargo:rustc-env=ELAGER_BUILD_TIME={built}");
    // package builds between two releases append "+git<N>.<hash>" to the
    // version from Cargo.toml (release.yml, push to main)
    let suffix = std::env::var("ELAGER_VERSION_SUFFIX").unwrap_or_default();
    if !suffix.chars().all(|c| c.is_ascii_alphanumeric() || "+.~-".contains(c)) {
        panic!("ELAGER_VERSION_SUFFIX enthält unzulässige Zeichen: {suffix:?}");
    }
    println!("cargo:rustc-env=ELAGER_VERSION_SUFFIX={suffix}");

    windows_resources();
}

/// Icon and version info for elager.exe. The build dependency exists only on
/// Windows hosts; a missing resource compiler costs the icon, not the build
/// (except with ELAGER_REQUIRE_WINRES=1, set by the release workflow for tags).
#[cfg(windows)]
fn windows_resources() {
    println!("cargo:rerun-if-changed=packaging/windows/elager.ico");
    println!("cargo:rerun-if-env-changed=ELAGER_REQUIRE_WINRES");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("packaging/windows/elager.ico")
        .set("ProductName", "ElageR")
        .set("FileDescription", "ElageR – Werkstatt- und Verkaufsverwaltung für Elektrotechnik")
        .set("CompanyName", "ElageR contributors")
        .set("LegalCopyright", "© 2026 ElageR contributors, AGPL-3.0-only");
    if let Err(e) = res.compile() {
        // release builds for signing need the version info (ProductName):
        // ELAGER_REQUIRE_WINRES=1 turns the warning into an error
        if std::env::var("ELAGER_REQUIRE_WINRES").as_deref() == Ok("1") {
            panic!("ElageR: Windows-Ressourcen (Symbol, Versionsangaben) nicht eingebunden, aber ELAGER_REQUIRE_WINRES=1: {e}");
        }
        println!("cargo:warning=ElageR: Windows-Ressourcen (Symbol, Versionsangaben) nicht eingebunden: {e}");
    }
}

#[cfg(not(windows))]
fn windows_resources() {}

/// Is the crate folder the top level of the git repository git finds?
fn own_repo() -> bool {
    let (Some(top), Ok(me)) = (git(&["rev-parse", "--show-toplevel"]), std::env::var("CARGO_MANIFEST_DIR")) else {
        return false;
    };
    match (std::fs::canonicalize(&top), std::fs::canonicalize(&me)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Output of a git command in the crate folder, None if git is missing or fails.
/// Variables of a calling git hook would point git at another index.
fn git(args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).env_remove("GIT_DIR").env_remove("GIT_INDEX_FILE").env_remove("GIT_WORK_TREE").output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Current time as ISO 8601 UTC, without extra build dependencies.
fn utc_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil date from days since 1970-01-01 (H. Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}
