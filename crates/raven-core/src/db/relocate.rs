//! Moving a database from where an older release kept it.
//!
//! Releases before the project was called Raven Budgeting kept the books in
//! `personal-accounting/pacc.db`. A frontend that now looks for
//! `raven-budgeting/raven.db` and finds nothing would create an empty
//! database there, which reads to the user as every receipt gone — and once
//! that empty file exists, nothing would ever look at the old one again.
//!
//! Rule 1 still holds: this module discovers nothing. The frontend works out
//! both paths by its own platform's rules and hands them over;
//! [`move_legacy_database`] only decides whether moving one onto the other is
//! safe, and does it in an order that survives being interrupted.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The files SQLite may keep beside a database, by the suffix it appends to
/// the database's name. In WAL mode `-wal` holds committed writes that have
/// not reached the main file yet, so a database moved without it is missing
/// its most recent work. `-journal` is the rollback journal, which a database
/// out of WAL mode can leave behind after a crash and needs in order to
/// recover.
const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];

/// Move the database at `legacy`, with its sidecar files, to `new`.
///
/// Returns `true` if it moved anything. Does nothing, and returns `false`,
/// when `new` already exists — whatever is there is somebody's data, and
/// never overwritten — or when there is nothing at `legacy`. Creates the
/// directory `new` goes in, and nothing else: the directory `legacy` was in
/// stays where it is, along with anything else in it.
///
/// The sidecars move first and the database last, so the database's arrival
/// is what marks the move as done. Interrupted before that, the next call
/// finds `new` still missing and finishes the job, its sidecars already in
/// place; the other way round, a database that had moved without its `-wal`
/// would stop every later call at the first check and leave that file behind
/// for good.
///
/// Fails, and moves nothing, if a sidecar is waiting at both ends: one of the
/// two belongs to a database that is not the one being moved, and there is no
/// way to know which to keep.
///
/// `legacy` and `new` are expected to be on one filesystem, as two
/// directories under one data directory are: a rename is what makes each step
/// all-or-nothing.
pub fn move_legacy_database(legacy: &Path, new: &Path) -> io::Result<bool> {
    if new.try_exists()? || !legacy.try_exists()? {
        return Ok(false);
    }

    let mut moves = Vec::new();
    for suffix in SIDECARS {
        let from = with_suffix(legacy, suffix);
        if !from.try_exists()? {
            continue;
        }
        let to = with_suffix(new, suffix);
        if to.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "cannot move {} to {}: {} is already there",
                    from.display(),
                    new.display(),
                    to.display()
                ),
            ));
        }
        moves.push((from, to));
    }

    if let Some(dir) = new.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    for (from, to) in moves {
        fs::rename(from, to)?;
    }
    fs::rename(legacy, new)?;
    Ok(true)
}

/// `path` with `suffix` appended to its file name, as SQLite names a
/// database's sidecars: `raven.db` → `raven.db-wal`.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dirs {
        _tmp: tempfile::TempDir,
        legacy: PathBuf,
        new: PathBuf,
    }

    fn dirs() -> Dirs {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join("personal-accounting").join("pacc.db");
        let new = tmp.path().join("raven-budgeting").join("raven.db");
        Dirs {
            legacy,
            new,
            _tmp: tmp,
        }
    }

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn an_existing_new_database_is_left_alone() {
        let d = dirs();
        write(&d.legacy, "old books");
        write(&with_suffix(&d.legacy, "-wal"), "old wal");
        write(&d.new, "new books");

        assert!(!move_legacy_database(&d.legacy, &d.new).unwrap());

        assert_eq!(read(&d.new), "new books");
        assert_eq!(read(&d.legacy), "old books");
        assert_eq!(read(&with_suffix(&d.legacy, "-wal")), "old wal");
        assert!(!with_suffix(&d.new, "-wal").exists());
    }

    #[test]
    fn a_legacy_database_moves_with_its_wal_and_shm() {
        let d = dirs();
        write(&d.legacy, "books");
        write(&with_suffix(&d.legacy, "-wal"), "wal");
        write(&with_suffix(&d.legacy, "-shm"), "shm");
        let neighbour = d.legacy.parent().unwrap().join("notes.txt");
        write(&neighbour, "not ours");

        assert!(move_legacy_database(&d.legacy, &d.new).unwrap());

        assert_eq!(read(&d.new), "books");
        assert_eq!(read(&with_suffix(&d.new, "-wal")), "wal");
        assert_eq!(read(&with_suffix(&d.new, "-shm")), "shm");
        assert!(!d.legacy.exists());
        assert!(!with_suffix(&d.legacy, "-wal").exists());
        assert!(!with_suffix(&d.legacy, "-shm").exists());
        // The old directory stays, and so does everything else in it.
        assert!(d.legacy.parent().unwrap().is_dir());
        assert_eq!(read(&neighbour), "not ours");
    }

    #[test]
    fn a_legacy_database_without_sidecars_moves_alone() {
        let d = dirs();
        write(&d.legacy, "books");

        assert!(move_legacy_database(&d.legacy, &d.new).unwrap());

        assert_eq!(read(&d.new), "books");
        for suffix in SIDECARS {
            assert!(!with_suffix(&d.new, suffix).exists(), "{suffix}");
        }
    }

    #[test]
    fn with_neither_nothing_happens() {
        let d = dirs();

        assert!(!move_legacy_database(&d.legacy, &d.new).unwrap());

        assert!(!d.new.exists());
        // Not even the directory: an empty one would be clutter left by a
        // program that had nothing to do.
        assert!(!d.new.parent().unwrap().exists());
    }

    #[test]
    fn a_move_interrupted_after_the_sidecars_is_finished() {
        let d = dirs();
        write(&d.legacy, "books");
        // Where a move that stopped between its renames would have left them.
        write(&with_suffix(&d.new, "-wal"), "wal");

        assert!(move_legacy_database(&d.legacy, &d.new).unwrap());

        assert_eq!(read(&d.new), "books");
        assert_eq!(read(&with_suffix(&d.new, "-wal")), "wal");
    }

    #[test]
    fn a_sidecar_at_both_ends_stops_everything() {
        let d = dirs();
        write(&d.legacy, "books");
        write(&with_suffix(&d.legacy, "-shm"), "old shm");
        write(&with_suffix(&d.legacy, "-wal"), "old wal");
        write(&with_suffix(&d.new, "-wal"), "someone else's wal");

        let err = move_legacy_database(&d.legacy, &d.new).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);

        // Nothing moved — not even the sidecar checked before the clash.
        assert_eq!(read(&d.legacy), "books");
        assert_eq!(read(&with_suffix(&d.legacy, "-shm")), "old shm");
        assert_eq!(read(&with_suffix(&d.legacy, "-wal")), "old wal");
        assert_eq!(read(&with_suffix(&d.new, "-wal")), "someone else's wal");
        assert!(!d.new.exists());
        assert!(!with_suffix(&d.new, "-shm").exists());
    }

    #[test]
    fn a_moved_database_opens_with_its_uncheckpointed_writes() {
        use crate::db::Db;

        let d = dirs();
        fs::create_dir_all(d.legacy.parent().unwrap()).unwrap();
        {
            let db = Db::open(&d.legacy).unwrap();
            db.conn()
                .execute_batch("PRAGMA wal_autocheckpoint = 0;")
                .unwrap();
            db.conn()
                .execute_batch(
                    "CREATE TABLE note (body TEXT) STRICT; INSERT INTO note VALUES ('kept');",
                )
                .unwrap();
            // Copy the files while the connection still has them open, so the
            // write is still only in the `-wal`: closing would checkpoint it
            // into the main file and prove nothing about the sidecars.
            let snapshot = d.legacy.parent().unwrap().join("snapshot");
            fs::create_dir_all(&snapshot).unwrap();
            for suffix in ["", "-wal"] {
                fs::copy(
                    with_suffix(&d.legacy, suffix),
                    with_suffix(&snapshot.join("pacc.db"), suffix),
                )
                .unwrap();
            }
            drop(db);
            fs::remove_file(&d.legacy).unwrap();
            let _ = fs::remove_file(with_suffix(&d.legacy, "-wal"));
            let _ = fs::remove_file(with_suffix(&d.legacy, "-shm"));
            for suffix in ["", "-wal"] {
                fs::rename(
                    with_suffix(&snapshot.join("pacc.db"), suffix),
                    with_suffix(&d.legacy, suffix),
                )
                .unwrap();
            }
        }
        assert!(with_suffix(&d.legacy, "-wal").metadata().unwrap().len() > 0);

        assert!(move_legacy_database(&d.legacy, &d.new).unwrap());

        let db = Db::open(&d.new).unwrap();
        let body: String = db
            .conn()
            .query_row("SELECT body FROM note", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body, "kept");
    }
}
