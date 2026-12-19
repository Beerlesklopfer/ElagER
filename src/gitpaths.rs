// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Which paths of a project folder or the library never go into a commit
//! (pure functions, no database, no server code): shared by the server
//! (`gitrepo`, `files`, `folderlocks`) and the workstation client `elager-cli`,
//! which includes this file as its own module, so that the client never commits
//! what the server would refuse in a push.

/// A file name that holds settings, secrets or a database (`*.ini`, `*.env`,
/// `*.pem`, SQLite files, ElagER's temporary upload files).
pub fn sensitive_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains(".elager-tmp") || [".ini", ".ini.bak", ".sq3", ".sqlite", ".sqlite3", ".db", ".env", ".pem"].iter().any(|e| n.ends_with(e))
}

/// A KiCad lock file, `~<file>.lck` (e.g. `~Board.kicad_pro.lck`).
pub fn is_lock_file(name: &str) -> bool {
    name.len() > 5 && name.starts_with('~') && name.get(name.len() - 4..).is_some_and(|e| e.eq_ignore_ascii_case(".lck"))
}

/// A file of the repository ElagER does not hand out: hidden components
/// (`.ssh/…`, `.env`; `.gitignore`/`.gitattributes` excepted) and sensitive names.
pub fn withheld(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    parts.iter().any(|c| c.starts_with('.') && !matches!(*c, ".gitignore" | ".gitattributes")) || parts.iter().any(|n| sensitive_name(n))
}

/// A path of a folder that is never committed (library, project folder),
/// whatever its `.gitignore` says: everything [`withheld`], KiCad lock files
/// (`~<file>.lck`, `*.lck`), backups (`*-backups`, folder or file) and
/// backup/temp files (`*~`, `~*`, `*.bak`, `_autosave-*`).
pub fn withheld_import(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let name = parts.last().copied().unwrap_or("");
    let lower = name.to_lowercase();
    withheld(path)
        || parts.iter().any(|d| d.to_lowercase().ends_with("-backups"))
        || is_lock_file(name)
        || lower.ends_with(".lck")
        || name.starts_with('~')
        || name.ends_with('~')
        || lower.ends_with(".bak")
        || name.starts_with("_autosave-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter() {
        for p in [".env", "a/.ssh/id", "EleLa.ini", "x/db.sq3", "~B.kicad_pro.lck", "B-backups/x.zip", "a.kicad_sch~", "x.bak", "_autosave-B.kicad_sch", "a/x.LCK"] {
            assert!(withheld_import(p), "{p}");
        }
        for p in [".gitignore", "B.kicad_pro", "sym/My.kicad_sym", "fp/My.pretty/R.kicad_mod", "3d/R.step"] {
            assert!(!withheld_import(p), "{p}");
        }
        assert!(is_lock_file("~a.lck") && !is_lock_file("~.lck") && !is_lock_file("a.lck"));
    }
}
