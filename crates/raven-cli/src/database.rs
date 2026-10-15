//! Finding the database file, and opening it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::Context;
use raven_core::db::{Db, move_legacy_database};

use crate::Cli;

impl Cli {
    /// `--db`, else the environment, else the XDG default — moving the
    /// database there first if an older release left it under its old name.
    ///
    /// Only the default is ever moved. A path given with `--db` or
    /// `$RAVEN_DB` is the user saying which file they mean, and it is opened
    /// exactly as given.
    pub(crate) fn db_path(&self) -> anyhow::Result<PathBuf> {
        if let Some(p) = &self.db {
            return Ok(p.clone());
        }
        let resolved = default_db_path(non_empty_env)?;
        if let Some(legacy) = &resolved.legacy {
            let moved = move_legacy_database(legacy, &resolved.path).with_context(|| {
                format!(
                    "could not move {} to {}",
                    legacy.display(),
                    resolved.path.display()
                )
            })?;
            if moved {
                // stderr, so that a command whose output is being piped
                // somewhere still says where the books went.
                eprintln!("moved {} to {}", legacy.display(), resolved.path.display());
            }
        }
        Ok(resolved.path)
    }
}

/// Where the database is, and where a release from before the rename kept it.
#[derive(Debug, PartialEq, Eq)]
struct DefaultDb {
    path: PathBuf,
    /// `None` when the path came from `$RAVEN_DB`, which is never moved.
    legacy: Option<PathBuf>,
}

/// The directory under the data directory, and the file in it, that releases
/// before the rename to Raven Budgeting used. Named here only so that
/// [`Cli::db_path`] can move a database it finds there.
const LEGACY_DIR: &str = "personal-accounting";
const LEGACY_FILE: &str = "pacc.db";

/// The default database location.
///
/// Hand-rolled rather than pulled from `dirs`/`directories`: this is the only
/// place in the workspace that knows a filesystem convention, and keeping it
/// to a dozen lines here is what lets `raven-core` stay path-free — and
/// therefore reusable on Android, where those crates are actively wrong.
///
/// `env` is the environment, passed in so the rules can be tested without
/// mutating the process's own, which every other test thread can see.
fn default_db_path(env: impl Fn(&str) -> Option<OsString>) -> anyhow::Result<DefaultDb> {
    if let Some(p) = env("RAVEN_DB") {
        return Ok(DefaultDb {
            path: PathBuf::from(p),
            legacy: None,
        });
    }
    let base = match env("XDG_DATA_HOME") {
        Some(v) => PathBuf::from(v),
        None => PathBuf::from(
            env("HOME")
                .context("neither --db, $RAVEN_DB, $XDG_DATA_HOME nor $HOME is set; pass --db")?,
        )
        .join(".local")
        .join("share"),
    };
    Ok(DefaultDb {
        path: base.join("raven-budgeting").join("raven.db"),
        legacy: Some(base.join(LEGACY_DIR).join(LEGACY_FILE)),
    })
}

pub(crate) fn non_empty_env(key: &str) -> Option<OsString> {
    std::env::var_os(key).filter(|v| !v.is_empty())
}

/// Open an existing database, refusing to create one by accident.
///
/// `Db::open` would happily create an empty file, which turns a typo in `--db`
/// into "all my data is gone" rather than an error.
pub(crate) fn open_existing(path: &Path) -> anyhow::Result<Db> {
    anyhow::ensure!(
        path.exists(),
        "no database at {} — run `raven init` first, or pass --db",
        path.display()
    );
    Db::open(path).with_context(|| format!("could not open {}", path.display()))
}

/// Creating the parent directory is the CLI's job, not the core's: the core is
/// handed a path and does not get to have filesystem opinions.
pub(crate) fn ensure_parent_dir(path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An environment holding exactly `vars`, and nothing from the process's.
    fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let vars: Vec<(String, OsString)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        move |key| {
            vars.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .filter(|v| !v.is_empty())
        }
    }

    #[test]
    fn the_default_path_carries_the_legacy_one_beside_it() {
        assert_eq!(
            default_db_path(env(&[("HOME", "/home/u")])).unwrap(),
            DefaultDb {
                path: PathBuf::from("/home/u/.local/share/raven-budgeting/raven.db"),
                legacy: Some(PathBuf::from(
                    "/home/u/.local/share/personal-accounting/pacc.db"
                )),
            }
        );
        assert_eq!(
            default_db_path(env(&[("HOME", "/home/u"), ("XDG_DATA_HOME", "/x")])).unwrap(),
            DefaultDb {
                path: PathBuf::from("/x/raven-budgeting/raven.db"),
                legacy: Some(PathBuf::from("/x/personal-accounting/pacc.db")),
            }
        );
    }

    #[test]
    fn an_explicit_raven_db_is_never_moved() {
        assert_eq!(
            default_db_path(env(&[("RAVEN_DB", "/books.db"), ("HOME", "/home/u")])).unwrap(),
            DefaultDb {
                path: PathBuf::from("/books.db"),
                legacy: None,
            }
        );
    }
}
