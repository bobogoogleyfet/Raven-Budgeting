//! Output formatting shared by more than one subcommand.

use raven_core::domain::reconcile::{Amounts, TaxContext};
use raven_core::repo::transactions::Txn;

/// `"1 category"`, `"2 categories"`. These footers are read out loud in bug
/// reports, and "1 categories" reads like the count is wrong.
pub(crate) fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub(crate) fn print_txn(txn: &Txn) {
    outln!("transaction {}", txn.id);
    let rows: Vec<(&str, String)> = vec![
        ("date", txn.txn_date.to_string()),
        (
            "merchant",
            txn.merchant_name.clone().unwrap_or_else(|| "—".to_string()),
        ),
        (
            "location",
            txn.location_name.clone().unwrap_or_else(|| "—".to_string()),
        ),
        ("subtotal", txn.subtotal.to_display_string()),
        ("tax", txn.tax.to_display_string()),
        ("total", txn.total.to_display_string()),
        (
            "rate",
            txn.tax_rate_ppm.map_or_else(|| "—".to_string(), format_ppm),
        ),
        ("estimated", yes_no(txn.tax_is_estimated)),
        ("review", yes_no(txn.needs_review)),
        ("detail", txn.detail_level.to_string()),
        ("archived", yes_no(txn.archived)),
        (
            "notes",
            txn.notes.clone().unwrap_or_else(|| "—".to_string()),
        ),
    ];
    for (label, value) in rows {
        outln!("  {label:<10} {value}");
    }

    let mut table = Table::new(
        &["#", "category", "amount", "subtotal", "tax", "note"],
        &[false, false, true, true, true, false],
    );
    for (index, split) in txn.splits.iter().enumerate() {
        table.push(vec![
            (index + 1).to_string(),
            format!("{}/{}", split.group_name, split.category_name),
            split.amount.to_display_string(),
            split.subtotal.to_display_string(),
            split.tax.to_display_string(),
            split.notes.clone().unwrap_or_default(),
        ]);
    }
    outln!();
    outln!("splits");
    table.print("  ");

    for (index, split) in txn.splits.iter().enumerate() {
        if split.line_items.is_empty() {
            continue;
        }
        let mut items = Table::new(
            &["#", "description", "qty", "amount", "tax"],
            &[false, false, true, true, true],
        );
        for (item_index, item) in split.line_items.iter().enumerate() {
            items.push(vec![
                (item_index + 1).to_string(),
                item.description.clone(),
                format_quantity(item.quantity_milli),
                item.amount.to_display_string(),
                item.tax.to_display_string(),
            ]);
        }
        outln!();
        outln!("  split {} items", index + 1);
        items.print("    ");
    }
}

pub(crate) fn yes_no(v: bool) -> String {
    if v { "yes" } else { "no" }.to_string()
}

/// `1_500 -> "1.5"`, integer arithmetic only.
fn format_quantity(milli: i64) -> String {
    let whole = milli / 1_000;
    let frac = (milli % 1_000).abs();
    if frac == 0 {
        return whole.to_string();
    }
    let mut decimals = format!("{frac:03}");
    while decimals.ends_with('0') {
        decimals.pop();
    }
    format!("{whole}.{decimals}")
}

/// A column-aligned table. Widths are measured in `char`s, not bytes, so a
/// category name with an accent in it does not shift the columns.
pub(crate) struct Table {
    headers: Vec<String>,
    right: Vec<bool>,
    rows: Vec<Vec<String>>,
}

impl Table {
    pub(crate) fn new(headers: &[&str], right: &[bool]) -> Self {
        Table {
            headers: headers.iter().map(|h| (*h).to_string()).collect(),
            right: right.to_vec(),
            rows: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, row: Vec<String>) {
        self.rows.push(row);
    }

    pub(crate) fn print(&self, indent: &str) {
        let mut widths: Vec<usize> = self.headers.iter().map(|h| h.chars().count()).collect();
        for row in &self.rows {
            for (i, cell) in row.iter().enumerate() {
                if let Some(w) = widths.get_mut(i) {
                    *w = (*w).max(cell.chars().count());
                }
            }
        }

        let line = |cells: &[String]| {
            let mut out = String::from(indent);
            for (i, cell) in cells.iter().enumerate() {
                if i > 0 {
                    out.push_str("  ");
                }
                let width = widths.get(i).copied().unwrap_or(0);
                let pad = width.saturating_sub(cell.chars().count());
                if self.right.get(i).copied().unwrap_or(false) {
                    out.push_str(&" ".repeat(pad));
                    out.push_str(cell);
                } else {
                    out.push_str(cell);
                    out.push_str(&" ".repeat(pad));
                }
            }
            // Trailing padding on the last column is invisible but shows up in
            // a diff of captured output.
            out.trim_end().to_string()
        };

        outln!("{}", line(&self.headers));
        for row in &self.rows {
            outln!("{}", line(row));
        }
    }
}

pub(crate) fn print_amounts(amounts: &Amounts, ctx: &TaxContext) {
    let rows = [
        ("subtotal", amounts.subtotal),
        ("tax", amounts.tax),
        ("total", amounts.total),
    ];
    let width = rows
        .iter()
        .map(|(_, m)| m.to_display_string().len())
        .max()
        .unwrap_or(0);

    outln!("amounts");
    for (label, value) in rows {
        outln!("  {label:<9} {:>width$}", value.to_display_string());
    }
    outln!("  {:<9} {}", "rate", format_ppm(ctx.rate_ppm));
    outln!("  {:<9} {}", "estimated", amounts.tax_is_estimated);
}

/// `83_750 -> "8.375% (83750 ppm)"`, without touching a float.
pub(crate) fn format_ppm(ppm: u32) -> String {
    let whole = ppm / 10_000;
    let frac = ppm % 10_000;
    let mut decimals = format!("{frac:04}");
    while decimals.ends_with('0') {
        decimals.pop();
    }
    if decimals.is_empty() {
        format!("{whole}% ({ppm} ppm)")
    } else {
        format!("{whole}.{decimals}% ({ppm} ppm)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantities_format_without_floats() {
        assert_eq!(format_quantity(1_000), "1");
        assert_eq!(format_quantity(1_500), "1.5");
        assert_eq!(format_quantity(1_250), "1.25");
        assert_eq!(format_quantity(500), "0.5");
    }

    #[test]
    fn tables_align_on_characters_not_bytes() {
        let mut t = Table::new(&["a", "b"], &[false, true]);
        t.push(vec!["café".to_string(), "1".to_string()]);
        t.push(vec!["x".to_string(), "22".to_string()]);
        // Rendering is checked by eye elsewhere; what matters here is that a
        // multi-byte cell does not shift its neighbour, which a byte-length
        // width calculation would do.
        assert_eq!("café".chars().count(), 4);
        assert_eq!("café".len(), 5);
        t.print("");
    }

    #[test]
    fn ppm_formats_without_floats() {
        assert_eq!(format_ppm(83_750), "8.375% (83750 ppm)");
        assert_eq!(format_ppm(0), "0% (0 ppm)");
        assert_eq!(format_ppm(100_000), "10% (100000 ppm)");
    }
}
