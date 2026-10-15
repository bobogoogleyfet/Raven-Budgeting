//! `raven` — headless CLI for Raven Budgeting.
//!
//! This is not throwaway scaffolding. It is the enforcement mechanism for the
//! core/UI boundary: if `raven` can do everything the GUI can, then the core is
//! genuinely UI-agnostic and a second frontend is a rendering exercise rather
//! than a re-implementation. It also stays useful forever for backfills,
//! debugging, and integrity checks.
//!
//! Note what this crate does *not* contain: arithmetic. It parses strings into
//! core types, calls into `raven-core`, and formats what comes back.
//!
//! # Output goes through [`outln!`], never `println!`
//!
//! Rust sets `SIGPIPE` to `SIG_IGN` before `main` runs, so a write to a closed
//! pipe returns `EPIPE` instead of killing the process — and `println!`
//! unwraps that into a panic. The visible result is that `raven report | head`
//! prints its first lines and then dies with "failed printing to stdout:
//! Broken pipe" and exit code 101, which any shell script reads as a real
//! failure. Piping into `head`, `grep -m1`, or quitting `less` early is
//! completely ordinary use of a reporting tool, so every line of output here
//! goes through [`outln!`].

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use commands::budget::{BudgetArgs, run_budget};
use commands::calc::{CalcArgs, run_calc};
use commands::categories::run_categories;
use commands::entry::{
    AddArgs, CategorizeArgs, InboxArgs, QuickAddArgs, RepeatArgs, run_add, run_categorize,
    run_inbox, run_quick_add, run_repeat,
};
use commands::export::{ExportArgs, run_export};
use commands::location::{LocationArgs, run_location};
use commands::maintenance::{BackupArgs, run_backup, run_doctor, run_init};
use commands::rates::{RatesArgs, run_rates};
use commands::report::{ReportArgs, run_report};
use commands::sync::{SyncArgs, run_sync};
use commands::transactions::{ListArgs, ShowArgs, run_delete, run_list, run_show};

/// `println!` that treats a closed pipe as a normal end of output.
///
/// See the module docs: `println!` panics on `EPIPE` because Rust ignores
/// `SIGPIPE`, which turns `raven list | head` into a crash. Exiting `0` here is
/// what every well-behaved Unix filter does — the reader got what it asked for
/// and stopped listening, which is not this program's error.
macro_rules! outln {
    () => { $crate::write_line(std::format_args!("")) };
    ($($arg:tt)*) => { $crate::write_line(std::format_args!($($arg)*)) };
}

fn write_line(args: std::fmt::Arguments<'_>) {
    use std::io::Write;

    let mut out = std::io::stdout().lock();
    if writeln!(out, "{args}").is_err() {
        // Deliberately not `anyhow` — there is nobody left to read the error,
        // and a non-zero exit would make a shell script think the report
        // failed when it merely ended early.
        std::process::exit(0);
    }
}

// Declared after `outln!`, which a `macro_rules!` macro has to be to be
// visible inside them.
mod clock;
mod commands;
mod database;
mod parse;
mod render;

#[derive(Parser)]
#[command(name = "raven", version, about = "Raven Budgeting — headless CLI")]
struct Cli {
    /// Database file. Defaults to `$RAVEN_DB`, else
    /// `$XDG_DATA_HOME/raven-budgeting/raven.db`, else
    /// `~/.local/share/raven-budgeting/raven.db`.
    ///
    /// Path resolution lives here and only here. `raven-core` never
    /// discovers a path — it is handed one — because path-discovery crates
    /// return meaningless answers on Android, where the data directory is
    /// only obtainable through the Java `Context`.
    #[arg(long, global = true, value_name = "PATH")]
    db: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print version and build information.
    Version,
    /// Reconcile subtotal/tax/total and preview a split, without a database.
    ///
    /// Examples:
    ///   raven calc --total 54.32 --rate 8.375
    ///   raven calc --total 100.00 --split 33.33 --split 33.33 --split remainder
    #[command(verbatim_doc_comment)]
    Calc(CalcArgs),
    /// Create the database, migrate it, and install the default categories.
    ///
    /// Safe to re-run: migrations are versioned and the seed is idempotent.
    Init,
    /// Report schema version, connection settings, row counts, and any
    /// invariant violations. Exits non-zero if anything is wrong.
    Doctor,
    /// Write a single-file, defragmented copy of the database (`VACUUM INTO`).
    Backup(BackupArgs),
    /// Record a transaction.
    ///
    /// Examples:
    ///   raven add --total 54.32 --merchant H-E-B --category Groceries
    ///   raven add --subtotal 50.00 --tax 4.19 --split "Groceries=30.00" --split "Household=remainder"
    ///   raven add --total 20.00 --category Groceries --item "Milk=3.49" --item "1:Bread=16.51"
    #[command(verbatim_doc_comment)]
    Add(AddArgs),
    /// List transactions, newest first.
    List(ListArgs),
    /// Show one transaction in full: header, splits, line items.
    Show(ShowArgs),
    /// Delete a transaction, with its splits and line items.
    ///
    /// Irreversible. For a receipt that should not exist — entered twice, or
    /// saved with the wrong amount — rather than for correcting one, which is
    /// what re-saving it does.
    #[command(verbatim_doc_comment)]
    Delete(ShowArgs),
    /// Record a total now and categorize it later, from `raven inbox`.
    QuickAdd(QuickAddArgs),
    /// The needs-categorizing queue, with the command to clear each entry.
    Inbox(InboxArgs),
    /// Assign categories to a transaction and clear its review flag.
    Categorize(CategorizeArgs),
    /// Draft a new transaction from a merchant's last one.
    Repeat(RepeatArgs),
    /// The category taxonomy — the valid values for `--category` and `--split`.
    Categories,
    /// Write the transactions to a spreadsheet, one row per split.
    ///
    /// Examples:
    ///   raven export --to 2026.xlsx --year 2026
    ///   raven export --to august.csv --month 2026-08
    #[command(verbatim_doc_comment)]
    Export(ExportArgs),
    /// List store locations and set their sales-tax rates.
    ///
    /// Examples:
    ///   raven location
    ///   raven location --name Home --rate 7.75
    ///   raven location --name "Boise, ID" --rate 6 --home
    #[command(verbatim_doc_comment)]
    Location(LocationArgs),
    /// Set budgets, and see how they are funded and how they are spent.
    ///
    /// Examples:
    ///   raven budget set --category "Car Insurance" --amount 1200 --period yearly
    ///   raven budget set --category Groceries --amount 400
    ///   raven budget status --month 2026-08
    ///   raven budget adjust --category "Car Insurance" --month 2026-03 --amount 1200
    #[command(verbatim_doc_comment)]
    Budget(BudgetArgs),
    /// Budgeted vs actual, categories down and months across.
    ///
    /// Examples:
    ///   raven report --year 2026
    ///   raven report --year 2026 --basis cashflow
    ///   raven report --from 2026-01 --to 2026-06
    #[command(verbatim_doc_comment)]
    Report(ReportArgs),
    /// Show or refresh Utah's published sales-tax rates.
    ///
    /// The state revises them on the first day of every quarter. With no flags
    /// this reports which quarter is installed and whether it is current.
    ///
    /// Examples:
    ///   raven rates
    ///   raven rates --update
    ///   raven rates --file 26q4combined.xlsx
    #[command(verbatim_doc_comment)]
    Rates(RatesArgs),
    /// Exchange changes with another device, through a file.
    ///
    /// There is no server. Each device writes what the other has not seen into
    /// an encrypted file; how that file travels — a synced folder, a stick, a
    /// cable — is deliberately not this program's business, which is what
    /// makes any of them work.
    ///
    /// Examples:
    ///   raven sync id
    ///   raven sync export --out ~/Dropbox/raven/laptop.paccsync
    ///   raven sync import ~/Dropbox/raven/phone.paccsync
    ///   raven sync status
    #[command(verbatim_doc_comment)]
    Sync(SyncArgs),
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    match &cli.command {
        Command::Version => {
            outln!("raven {}", env!("CARGO_PKG_VERSION"));
        }
        Command::Calc(args) => run_calc(args)?,
        Command::Init => run_init(&cli.db_path()?)?,
        Command::Doctor => {
            if !run_doctor(&cli.db_path()?)? {
                // A non-zero exit is what makes `raven doctor` usable from a
                // pre-backup script or a CI step.
                std::process::exit(1);
            }
        }
        Command::Backup(args) => run_backup(&cli.db_path()?, &args.to)?,
        Command::Add(args) => run_add(&cli.db_path()?, args)?,
        Command::List(args) => run_list(&cli.db_path()?, args)?,
        Command::Show(args) => run_show(&cli.db_path()?, args.id)?,
        Command::Delete(args) => run_delete(&cli.db_path()?, args.id)?,
        Command::QuickAdd(args) => run_quick_add(&cli.db_path()?, args)?,
        Command::Inbox(args) => run_inbox(&cli, args)?,
        Command::Categorize(args) => run_categorize(&cli.db_path()?, args)?,
        Command::Repeat(args) => run_repeat(&cli.db_path()?, args)?,
        Command::Categories => run_categories(&cli.db_path()?)?,
        Command::Export(args) => run_export(&cli.db_path()?, args)?,
        Command::Location(args) => run_location(&cli.db_path()?, args)?,
        Command::Budget(args) => run_budget(&cli.db_path()?, args)?,
        Command::Report(args) => run_report(&cli.db_path()?, args)?,
        Command::Rates(args) => run_rates(&cli.db_path()?, args)?,
        Command::Sync(args) => run_sync(&cli.db_path()?, args)?,
    }

    Ok(())
}
