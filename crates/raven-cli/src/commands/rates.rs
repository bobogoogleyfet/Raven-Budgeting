//! `raven rates`: Utah's published sales-tax rates.

use std::path::{Path, PathBuf};

use anyhow::Context;
use chrono::Local;
use clap::Args;
use raven_core::repo::tax_areas;
use raven_core::service::rates as rates_service;

use crate::database::open_existing;

#[derive(Args)]
pub(crate) struct RatesArgs {
    /// Download this quarter's publication and install it.
    #[arg(long)]
    update: bool,

    /// Install a workbook already on disk, instead of downloading one.
    ///
    /// For a machine with no route to the internet: fetch the file elsewhere
    /// and carry it over. The URL is printed by `raven rates`.
    #[arg(long, value_name = "PATH", conflicts_with = "update")]
    file: Option<PathBuf>,

    /// Which quarter `--file` holds. Defaults to the current one.
    #[arg(long, value_name = "YYYYQn", value_parser = parse_quarter)]
    quarter: Option<raven_core::Quarter>,
}

/// `"2026Q3"` → the quarter.
fn parse_quarter(text: &str) -> Result<raven_core::Quarter, String> {
    let (year, quarter) = text
        .split_once(['Q', 'q'])
        .ok_or_else(|| format!("`{text}` is not a quarter like 2026Q3"))?;
    let year = year
        .trim()
        .parse()
        .map_err(|_| format!("`{year}` is not a year"))?;
    let quarter = quarter
        .trim()
        .parse()
        .map_err(|_| format!("`{quarter}` is not a quarter number"))?;
    raven_core::Quarter::new(year, quarter)
        .ok_or_else(|| format!("`{text}` is not a quarter like 2026Q3"))
}

/// Utah's published rates: what is installed, and refreshing it.
pub(crate) fn run_rates(path: &Path, args: &RatesArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let today = Local::now().date_naive();

    if let Some(file) = &args.file {
        let quarter = args
            .quarter
            .unwrap_or_else(|| rates_service::wanted_quarter(today));
        let bytes =
            std::fs::read(file).with_context(|| format!("could not read {}", file.display()))?;
        let installed = rates_service::install_workbook(&db, &bytes, quarter)?;
        report_installed(quarter, installed);
        return Ok(());
    }

    if args.update {
        let quarter = args
            .quarter
            .unwrap_or_else(|| rates_service::wanted_quarter(today));
        let url = raven_core::rates::workbook_url(quarter);
        outln!("fetching {url}");
        // Recorded before the result is known: an attempt that failed is still
        // an attempt, and without it a machine with no route out would retry on
        // every single command.
        rates_service::record_check(&db)?;
        let bytes = download(&url)?;
        let installed = rates_service::install_workbook(&db, &bytes, quarter)?;
        report_installed(quarter, installed);
        return Ok(());
    }

    let release = tax_areas::release(&db)?;
    let current = rates_service::wanted_quarter(today);
    match &release {
        Some(release) => {
            outln!(
                "  installed  {} ({} jurisdictions), in effect {}",
                release.quarter,
                tax_areas::count(&db)?,
                release.effective_on
            );
            outln!("  source     {}", release.source_url);
            match &release.checked_at {
                Some(checked) => outln!("  checked    {checked}"),
                None => outln!("  checked    never"),
            }
            if release.quarter == current.to_string() {
                outln!("  status     current");
            } else {
                outln!("  status     superseded by {current} — run `raven rates --update`");
            }
        }
        None => outln!("no rates installed — run `raven init`"),
    }
    Ok(())
}

fn report_installed(quarter: raven_core::Quarter, installed: rates_service::Installed) {
    outln!("installed {quarter}: {} jurisdictions", installed.areas);
    if installed.locations_updated > 0 {
        outln!(
            "  {} location{} moved to the new rates",
            installed.locations_updated,
            if installed.locations_updated == 1 {
                ""
            } else {
                "s"
            }
        );
    }
}

/// Fetch a URL into memory.
///
/// Deliberately duplicated in the desktop shim rather than shared. The core
/// does no networking (see its rule 1), and an HTTP client is the part most
/// likely to differ per platform — a phone build may have to go through the
/// system stack for proxying and battery reasons. What *is* shared is every
/// decision worth getting right: which quarter, which URL, whether the file is
/// the one that was asked for. That all lives in `service::rates`.
fn download(url: &str) -> anyhow::Result<Vec<u8>> {
    let mut response = ureq::get(url)
        .call()
        .with_context(|| format!("could not fetch {url}"))?;
    let bytes = response
        .body_mut()
        .with_config()
        // A quarter's workbook is a quarter of a megabyte. A cap keeps a
        // redirect to something enormous from being read into memory on a
        // phone; it is thirty times the real size, so it only ever fires on
        // something that is not the file.
        .limit(8 * 1024 * 1024)
        .read_to_vec()
        .with_context(|| format!("could not read the response from {url}"))?;
    Ok(bytes)
}
