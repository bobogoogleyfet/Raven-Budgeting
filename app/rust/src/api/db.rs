//! The open database, and the path it lives at.
//!
//! Path resolution lives here, exactly as it lives in `raven-cli` and in
//! the CLI. `raven-core` is handed a path and never discovers one
//! — boundary rule 1, which exists because path-discovery crates return
//! meaningless results on Android. The rules below are copied from those two
//! frontends deliberately: all three must land on the same `raven.db`, and a
//! fourth answer would read to the user as data loss. The demo build is the
//! one deliberate fourth answer — it must never land on that file.

#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

use raven_core::db::{Db, seed_defaults};
use raven_core::service::rates as rates_service;

use crate::error::to_message;

/// The handle, opened once and kept for the life of the process.
///
/// `rusqlite::Connection` is `Send` but not `Sync`, so the mutex is required
/// rather than defensive: one process, one database, opened once.
/// SQLite serialises at the file level anyway, and the core is synchronous.
struct Handle {
    db: Mutex<Db>,
    path: PathBuf,
}

static HANDLE: OnceLock<Handle> = OnceLock::new();

/// Open (creating if absent), migrate and seed the database.
///
/// Returns the resolved path, so the UI can show which file it is looking at.
///
/// Deliberately not `#[frb(sync)]`: on a desktop or a phone an `async`
/// function runs on one of the executor's threads (see `api`), which is what
/// makes a blocking SQLite call acceptable to a UI. Marking it `sync` would
/// put the migration on the UI thread instead.
///
/// `app_data_dir` is the platform's per-app directory, which only Dart can ask
/// for (`path_provider`) and Rust has no business guessing. Desktop passes
/// `null` and the XDG rules apply. A browser passes `null` too, and there it
/// is ignored along with the rules: the database is a name in IndexedDB, and
/// the returned "path" is that name.
///
/// `demo` is the `RAVEN_DEMO` build flag, which only Dart can see: it is a
/// `--dart-define`, compiled into the Dart snapshot, and this library is built
/// by Cargo without it. `database_path` says what it changes, and
/// `browser::database_file` what it changes on the web.
pub async fn open_database(app_data_dir: Option<String>, demo: bool) -> Result<String, String> {
    if let Some(open) = HANDLE.get() {
        // A hot restart re-runs Dart's `main()` against a library that is
        // still loaded. Re-opening would be wrong, not merely wasteful.
        log::info!("database already open at {}", open.path.display());
        return Ok(open.path.display().to_string());
    }

    // In a browser there is no directory and no environment to consult, and
    // `app_data_dir` is always null: the file is a name inside IndexedDB.
    #[cfg(all(target_family = "wasm", target_os = "unknown"))]
    let path = {
        let _ = app_data_dir;
        let file = crate::browser::database_file(demo);
        crate::browser::prepare(file).await?;
        PathBuf::from(file)
    };

    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    let path = prepare(database_path(app_data_dir, demo, |key| {
        std::env::var_os(key).filter(|v| !v.is_empty())
    })?)?;

    let db = Db::open(&path).map_err(to_message)?;
    seed_defaults(&db).map_err(to_message)?;
    rates_service::ensure_installed(&db).map_err(to_message)?;
    raven_core::adopt_published_areas(&db).map_err(to_message)?;
    log::info!("opened {}", path.display());

    let open = HANDLE.get_or_init(|| Handle {
        db: Mutex::new(db),
        path,
    });
    Ok(open.path.display().to_string())
}

/// The open database, for the duration of one call.
pub(crate) fn locked() -> Result<MutexGuard<'static, Db>, String> {
    let open = HANDLE
        .get()
        .ok_or_else(|| "the database is not open yet".to_string())?;
    open.db.lock().map_err(to_message)
}

/// `$RAVEN_DB`, else `$XDG_DATA_HOME`, else `~/.local/share` — the CLI's rules,
/// in the CLI's order. On mobile the platform directory wins outright, which
/// is how the CLI resolves it there too.
///
/// The demo is a separate app and gets a separate answer on desktop, where
/// nothing else would keep the two apart: `raven-budgeting-demo` beside
/// the real directory, and `$RAVEN_DEMO_DB` in place of `$RAVEN_DB`. Not
/// `$RAVEN_DB` as well, because that variable exists to name the real books —
/// it is how the CLI and the app are pointed at the same file, so a user who
/// exports it in a shell profile has made it the real default, and a demo that
/// honoured it would open that file and let a demonstration write into it. On
/// mobile the per-app directory already belongs to the demo, because the demo
/// is installed under a package and bundle id of its own.
///
/// Releases from before the rename to Raven Budgeting kept the real books at
/// `personal-accounting/pacc.db` on desktop and `pacc.db` in the per-app
/// directory on mobile. The default path for the real app carries that old
/// one with it, for [`prepare`] to move; the demo's never does, and nor does
/// a path the user named with `$RAVEN_DB`.
///
/// `env` is the environment, passed in so the rules can be tested without
/// mutating the process's own — which every other test thread can see.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
fn database_path(
    app_data_dir: Option<String>,
    demo: bool,
    env: impl Fn(&str) -> Option<OsString>,
) -> Result<Resolved, String> {
    // Only the real app's default ever had books under the old name worth
    // moving. The demo's are rebuilt from nothing by `scripts/demo.sh`.
    let legacy = |dir: PathBuf| (!demo).then(|| dir.join(LEGACY_FILE));
    if let Some(dir) = app_data_dir.filter(|d| !d.is_empty()) {
        let dir = PathBuf::from(dir);
        return Ok(Resolved {
            path: dir.join("raven.db"),
            legacy: legacy(dir),
        });
    }
    let (explicit, dir) = if demo {
        ("RAVEN_DEMO_DB", "raven-budgeting-demo")
    } else {
        ("RAVEN_DB", "raven-budgeting")
    };
    if let Some(path) = env(explicit) {
        return Ok(Resolved {
            path: PathBuf::from(path),
            legacy: None,
        });
    }
    let base = match env("XDG_DATA_HOME") {
        Some(v) => PathBuf::from(v),
        None => PathBuf::from(
            env("HOME")
                .ok_or_else(|| format!("neither ${explicit}, $XDG_DATA_HOME nor $HOME is set"))?,
        )
        .join(".local")
        .join("share"),
    };
    Ok(Resolved {
        path: base.join(dir).join("raven.db"),
        legacy: legacy(base.join(LEGACY_DIR)),
    })
}

/// Where the database is, and where a release from before the rename would
/// have left it.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
#[derive(Debug, PartialEq, Eq)]
struct Resolved {
    path: PathBuf,
    /// `None` for the demo and for a path the user named: neither is moved.
    legacy: Option<PathBuf>,
}

/// The directory under the data directory, and the file name, that releases
/// before the rename used. Named only so that [`prepare`] can move them.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
const LEGACY_DIR: &str = "personal-accounting";
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
const LEGACY_FILE: &str = "pacc.db";

/// Make `resolved.path` ready for `Db::open`: move a database an older
/// release left at `resolved.legacy` there, then create the directory it goes
/// in if nothing did.
///
/// The move has to come first. `Db::open` creates whatever file it is handed,
/// so opening the new path before looking at the old one would leave an empty
/// database there, and with it the old books unreachable — the move refuses
/// to overwrite anything, and that empty file would be something.
///
/// Creating the directory is here rather than in the core because it is a
/// filesystem policy decision, and policy belongs to the frontend.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
fn prepare(resolved: Resolved) -> Result<PathBuf, String> {
    let Resolved { path, legacy } = resolved;
    if let Some(legacy) = legacy {
        let moved = raven_core::db::move_legacy_database(&legacy, &path).map_err(|e| {
            format!(
                "could not move {} to {}: {e}",
                legacy.display(),
                path.display()
            )
        })?;
        if moved {
            log::info!("moved {} to {}", legacy.display(), path.display());
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(to_message)?;
    }
    Ok(path)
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

    fn resolve(app_data_dir: Option<&str>, demo: bool, vars: &[(&str, &str)]) -> Resolved {
        database_path(app_data_dir.map(str::to_string), demo, env(vars)).unwrap()
    }

    fn path(app_data_dir: Option<&str>, demo: bool, vars: &[(&str, &str)]) -> PathBuf {
        resolve(app_data_dir, demo, vars).path
    }

    fn legacy(app_data_dir: Option<&str>, demo: bool, vars: &[(&str, &str)]) -> Option<PathBuf> {
        resolve(app_data_dir, demo, vars).legacy
    }

    #[test]
    fn the_real_apps_default_carries_where_older_releases_kept_it() {
        assert_eq!(
            legacy(None, false, &[("HOME", "/home/u")]),
            Some(PathBuf::from(
                "/home/u/.local/share/personal-accounting/pacc.db"
            ))
        );
        assert_eq!(
            legacy(None, false, &[("HOME", "/home/u"), ("XDG_DATA_HOME", "/x")]),
            Some(PathBuf::from("/x/personal-accounting/pacc.db"))
        );
        // On mobile the directory is the platform's and has not changed; only
        // the file name has.
        assert_eq!(
            legacy(Some("/data/app/files"), false, &[]),
            Some(PathBuf::from("/data/app/files/pacc.db"))
        );
    }

    #[test]
    fn nothing_is_moved_for_the_demo_or_a_path_the_user_named() {
        let vars = [
            ("HOME", "/home/u"),
            ("RAVEN_DB", "/books.db"),
            ("RAVEN_DEMO_DB", "/demo.db"),
        ];
        assert_eq!(legacy(None, false, &vars), None);
        assert_eq!(legacy(None, true, &vars), None);
        assert_eq!(legacy(None, true, &[("HOME", "/home/u")]), None);
        assert_eq!(legacy(Some("/data/app/files"), true, &[]), None);
    }

    /// The whole desktop path, against a real directory: what `open_database`
    /// does before it opens anything.
    fn prepared(home: &std::path::Path, demo: bool, vars: &[(&str, &str)]) -> PathBuf {
        let home = home.to_str().unwrap();
        let mut all = vec![("HOME", home)];
        all.extend_from_slice(vars);
        prepare(database_path(None, demo, env(&all)).unwrap()).unwrap()
    }

    fn put(path: &std::path::Path, contents: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn prepare_moves_the_old_books_with_their_wal_and_shm() {
        let home = tempfile::tempdir().unwrap();
        let old = home.path().join(".local/share/personal-accounting");
        put(&old.join("pacc.db"), "books");
        put(&old.join("pacc.db-wal"), "wal");
        put(&old.join("pacc.db-shm"), "shm");

        let path = prepared(home.path(), false, &[]);

        let new = home.path().join(".local/share/raven-budgeting");
        assert_eq!(path, new.join("raven.db"));
        assert_eq!(
            std::fs::read_to_string(new.join("raven.db")).unwrap(),
            "books"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("raven.db-wal")).unwrap(),
            "wal"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("raven.db-shm")).unwrap(),
            "shm"
        );
        assert!(old.is_dir());
        assert!(!old.join("pacc.db").exists());
    }

    #[test]
    fn prepare_renames_the_old_file_in_a_phones_own_directory() {
        let files = tempfile::tempdir().unwrap();
        let dir = files.path().to_str().unwrap().to_string();
        put(&files.path().join("pacc.db"), "books");
        put(&files.path().join("pacc.db-wal"), "wal");

        let path = prepare(database_path(Some(dir.clone()), false, env(&[])).unwrap()).unwrap();

        assert_eq!(path, files.path().join("raven.db"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "books");
        assert_eq!(
            std::fs::read_to_string(files.path().join("raven.db-wal")).unwrap(),
            "wal"
        );
        assert!(!files.path().join("pacc.db").exists());

        // The demo app's directory is its own, and its old file stays put.
        put(&files.path().join("pacc.db"), "demo books");
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(files.path().join("raven.db-wal")).unwrap();
        prepare(database_path(Some(dir), true, env(&[])).unwrap()).unwrap();
        assert!(!path.exists());
        assert_eq!(
            std::fs::read_to_string(files.path().join("pacc.db")).unwrap(),
            "demo books"
        );
    }

    #[test]
    fn prepare_leaves_an_existing_new_database_alone() {
        let home = tempfile::tempdir().unwrap();
        let old = home.path().join(".local/share/personal-accounting/pacc.db");
        let new = home.path().join(".local/share/raven-budgeting/raven.db");
        put(&old, "old books");
        put(&new, "new books");

        assert_eq!(prepared(home.path(), false, &[]), new);

        assert_eq!(std::fs::read_to_string(&new).unwrap(), "new books");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "old books");
    }

    #[test]
    fn prepare_with_nothing_anywhere_only_makes_the_directory() {
        let home = tempfile::tempdir().unwrap();

        let path = prepared(home.path(), false, &[]);

        assert!(path.parent().unwrap().is_dir());
        assert!(!path.exists());
        assert!(
            !home
                .path()
                .join(".local/share/personal-accounting")
                .exists()
        );
    }

    #[test]
    fn prepare_moves_nothing_for_an_explicit_path_or_the_demo() {
        let home = tempfile::tempdir().unwrap();
        let old = home.path().join(".local/share/personal-accounting/pacc.db");
        put(&old, "old books");
        let named = home.path().join("named/books.db");

        assert_eq!(
            prepared(home.path(), false, &[("RAVEN_DB", named.to_str().unwrap())]),
            named
        );
        let demo = prepared(home.path(), true, &[]);

        assert_eq!(std::fs::read_to_string(&old).unwrap(), "old books");
        assert!(!named.exists());
        assert!(!demo.exists());
        assert!(!home.path().join(".local/share/raven-budgeting").exists());
    }

    #[test]
    fn the_real_app_keeps_the_clis_rules() {
        let home = [("HOME", "/home/u")];
        assert_eq!(
            path(None, false, &home),
            PathBuf::from("/home/u/.local/share/raven-budgeting/raven.db")
        );
        assert_eq!(
            path(None, false, &[("HOME", "/home/u"), ("XDG_DATA_HOME", "/x")]),
            PathBuf::from("/x/raven-budgeting/raven.db")
        );
        assert_eq!(
            path(
                None,
                false,
                &[("RAVEN_DB", "/books.db"), ("XDG_DATA_HOME", "/x")]
            ),
            PathBuf::from("/books.db")
        );
    }

    #[test]
    fn the_demo_lives_beside_the_real_directory_not_in_it() {
        assert_eq!(
            path(None, true, &[("HOME", "/home/u")]),
            PathBuf::from("/home/u/.local/share/raven-budgeting-demo/raven.db")
        );
        assert_eq!(
            path(None, true, &[("HOME", "/home/u"), ("XDG_DATA_HOME", "/x")]),
            PathBuf::from("/x/raven-budgeting-demo/raven.db")
        );
    }

    #[test]
    fn the_demo_does_not_follow_raven_db_to_the_real_books() {
        let real = "/home/u/.local/share/raven-budgeting/raven.db";
        assert_eq!(
            path(None, true, &[("RAVEN_DB", real), ("HOME", "/home/u")]),
            PathBuf::from("/home/u/.local/share/raven-budgeting-demo/raven.db")
        );
    }

    #[test]
    fn the_demo_takes_its_own_explicit_path() {
        let vars = [
            ("RAVEN_DEMO_DB", "/tmp/demo/raven.db"),
            ("RAVEN_DB", "/books.db"),
        ];
        assert_eq!(path(None, true, &vars), PathBuf::from("/tmp/demo/raven.db"));
        // And the real app does not take the demo's.
        assert_eq!(path(None, false, &vars), PathBuf::from("/books.db"));
    }

    #[test]
    fn the_platform_directory_wins_on_mobile() {
        let vars = [("RAVEN_DB", "/books.db"), ("RAVEN_DEMO_DB", "/demo.db")];
        for demo in [false, true] {
            assert_eq!(
                path(Some("/data/app/files"), demo, &vars),
                PathBuf::from("/data/app/files/raven.db")
            );
        }
    }

    #[test]
    fn with_no_home_at_all_it_says_which_variable_would_have_done() {
        let err = database_path(None, true, env(&[])).unwrap_err();
        assert!(err.contains("$RAVEN_DEMO_DB"), "{err}");
        let err = database_path(None, false, env(&[])).unwrap_err();
        assert!(err.contains("$RAVEN_DB"), "{err}");
    }
}
