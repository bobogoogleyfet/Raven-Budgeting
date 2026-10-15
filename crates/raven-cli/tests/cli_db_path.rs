//! Black-box tests for where `raven` finds its database when not told.
//!
//! Releases before the rename kept the books at
//! `personal-accounting/pacc.db` under the data directory. These run the real
//! binary against a data directory of their own and check that a database
//! left there is moved to `raven-budgeting/raven.db` — and that nothing is
//! moved when the user named a file, or when the new one already exists.

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use tempfile::TempDir;

struct DataDir {
    dir: TempDir,
}

impl DataDir {
    fn new() -> DataDir {
        DataDir {
            dir: tempfile::tempdir().expect("tempdir"),
        }
    }

    fn legacy(&self) -> PathBuf {
        self.dir.path().join("personal-accounting").join("pacc.db")
    }

    fn new_path(&self) -> PathBuf {
        self.dir.path().join("raven-budgeting").join("raven.db")
    }

    /// `raven` with this directory as `$XDG_DATA_HOME`, and nothing else in
    /// the environment that could name a database.
    fn raven(&self) -> Command {
        let mut cmd = Command::cargo_bin("raven").expect("the raven binary must build");
        cmd.env_remove("RAVEN_DB")
            .env("XDG_DATA_HOME", self.dir.path())
            .env("HOME", self.dir.path());
        cmd
    }

    /// Returns (success, stdout + stderr).
    fn run(&self, cmd: &mut Command) -> (bool, String) {
        let out = cmd.output().expect("run raven");
        (
            out.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    }

    /// A real database at `path`, made the way a user would have made it.
    fn init_at(&self, path: &Path) {
        let (ok, text) = self.run(self.raven().arg("--db").arg(path).arg("init"));
        assert!(ok, "init must succeed:\n{text}");
    }
}

#[test]
fn a_database_from_before_the_rename_is_moved_and_opened() {
    let d = DataDir::new();
    std::fs::create_dir_all(d.legacy().parent().unwrap()).unwrap();
    d.init_at(&d.legacy());
    let neighbour = d.legacy().parent().unwrap().join("export.xlsx");
    std::fs::write(&neighbour, "someone's spreadsheet").unwrap();

    let (ok, text) = d.run(d.raven().arg("categories"));
    assert!(ok, "categories must succeed on the moved database:\n{text}");
    assert!(
        text.contains("Groceries"),
        "expected the seeded categories:\n{text}"
    );
    assert!(text.contains("moved"), "the move must be reported:\n{text}");

    assert!(d.new_path().is_file());
    assert!(!d.legacy().exists());
    // The old directory stays, and so does everything else in it.
    assert!(d.legacy().parent().unwrap().is_dir());
    assert_eq!(
        std::fs::read_to_string(&neighbour).unwrap(),
        "someone's spreadsheet"
    );
}

#[test]
fn an_existing_new_database_is_never_overwritten() {
    let d = DataDir::new();
    std::fs::create_dir_all(d.new_path().parent().unwrap()).unwrap();
    d.init_at(&d.new_path());
    std::fs::create_dir_all(d.legacy().parent().unwrap()).unwrap();
    std::fs::write(d.legacy(), "the old books").unwrap();

    let (ok, text) = d.run(d.raven().arg("categories"));
    assert!(ok, "categories must succeed on the new database:\n{text}");
    assert!(
        text.contains("Groceries"),
        "expected the seeded categories:\n{text}"
    );
    assert!(!text.contains("moved"), "nothing should move:\n{text}");

    assert_eq!(
        std::fs::read_to_string(d.legacy()).unwrap(),
        "the old books"
    );
}

#[test]
fn a_path_given_with_db_or_raven_db_moves_nothing() {
    let d = DataDir::new();
    std::fs::create_dir_all(d.legacy().parent().unwrap()).unwrap();
    std::fs::write(d.legacy(), "the old books").unwrap();
    let elsewhere = d.dir.path().join("elsewhere.db");
    d.init_at(&elsewhere);

    let (ok, text) = d.run(d.raven().arg("--db").arg(&elsewhere).arg("categories"));
    assert!(ok, "categories --db must succeed:\n{text}");
    let (ok, text) = d.run(d.raven().env("RAVEN_DB", &elsewhere).arg("categories"));
    assert!(ok, "categories with $RAVEN_DB must succeed:\n{text}");

    assert_eq!(
        std::fs::read_to_string(d.legacy()).unwrap(),
        "the old books"
    );
    assert!(!d.new_path().parent().unwrap().exists());
}

#[test]
fn with_no_database_anywhere_init_makes_only_the_new_one() {
    let d = DataDir::new();

    let (ok, text) = d.run(d.raven().arg("init"));
    assert!(ok, "init must succeed:\n{text}");

    assert!(d.new_path().is_file());
    assert!(!d.legacy().parent().unwrap().exists());
}
