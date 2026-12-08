//! Argument parsers shared by more than one subcommand.

use raven_core::Money;
use raven_core::domain::splits::SplitAmount;

pub(crate) fn parse_money(s: &str) -> Result<Money, String> {
    Money::parse(s).map_err(|e| e.to_string())
}

/// `"8.375"` or `"8.375%"` -> `83_750` parts per million.
pub(crate) fn parse_percent_ppm(s: &str) -> Result<u32, String> {
    // percent -> ppm is a factor of 10 000, so four decimal places of percent
    // are exactly representable and a fifth is not.
    let scaled = parse_scaled_decimal(s, 4)?;
    u32::try_from(scaled).map_err(|_| format!("rate `{s}` is too large"))
}

/// `"33.33"` -> `3_333` basis points.
fn parse_percent_bp(s: &str) -> Result<u32, String> {
    let scaled = parse_scaled_decimal(s, 2)?;
    u32::try_from(scaled).map_err(|_| format!("percentage `{s}` is too large"))
}

/// Parse a non-negative decimal into a fixed-point integer with `places`
/// digits of fraction. Integer arithmetic only — a float here would be exactly
/// the bug this crate exists to prevent.
fn parse_scaled_decimal(s: &str, places: u32) -> Result<u64, String> {
    let t = s.trim().trim_end_matches('%').trim();
    if t.is_empty() {
        return Err("expected a number".to_string());
    }
    let (int_part, frac_part) = t.split_once('.').unwrap_or((t, ""));
    let places = places as usize;
    if frac_part.len() > places {
        return Err(format!(
            "`{s}` has more than {places} decimal places of precision"
        ));
    }
    if !int_part.chars().all(|c| c.is_ascii_digit())
        || !frac_part.chars().all(|c| c.is_ascii_digit())
    {
        return Err(format!("`{s}` is not a non-negative number"));
    }
    if int_part.is_empty() && frac_part.is_empty() {
        return Err(format!("`{s}` is not a number"));
    }

    let scale = 10_u64.pow(u32::try_from(places).unwrap_or(0));
    let whole: u64 = if int_part.is_empty() {
        0
    } else {
        int_part
            .parse()
            .map_err(|_| format!("`{s}` is out of range"))?
    };
    let mut frac: u64 = if frac_part.is_empty() {
        0
    } else {
        frac_part
            .parse()
            .map_err(|_| format!("`{s}` is out of range"))?
    };
    for _ in frac_part.len()..places {
        frac *= 10;
    }

    whole
        .checked_mul(scale)
        .and_then(|v| v.checked_add(frac))
        .ok_or_else(|| format!("`{s}` is out of range"))
}

/// `remainder`, `33.33%`, or a plain amount.
pub(crate) fn parse_split(s: &str) -> Result<SplitAmount, String> {
    let t = s.trim();
    if t.eq_ignore_ascii_case("remainder") || t.eq_ignore_ascii_case("rest") {
        return Ok(SplitAmount::Remainder);
    }
    if let Some(pct) = t.strip_suffix('%') {
        return Ok(SplitAmount::Percent(parse_percent_bp(pct)?));
    }
    Ok(SplitAmount::Fixed(parse_money(t)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_to_ppm() {
        assert_eq!(parse_percent_ppm("8.375").unwrap(), 83_750);
        assert_eq!(parse_percent_ppm("8.375%").unwrap(), 83_750);
        assert_eq!(parse_percent_ppm("0").unwrap(), 0);
        assert_eq!(parse_percent_ppm("10").unwrap(), 100_000);
        assert_eq!(parse_percent_ppm(".5").unwrap(), 5_000);
        assert!(parse_percent_ppm("8.37501").is_err());
        assert!(parse_percent_ppm("-1").is_err());
        assert!(parse_percent_ppm("abc").is_err());
    }

    #[test]
    fn splits_parse_in_all_three_forms() {
        assert_eq!(parse_split("remainder").unwrap(), SplitAmount::Remainder);
        assert_eq!(parse_split("33.33%").unwrap(), SplitAmount::Percent(3_333));
        assert_eq!(
            parse_split("33.33").unwrap(),
            SplitAmount::Fixed(Money::from_cents(3_333))
        );
        assert_eq!(
            parse_split("$1,234.50").unwrap(),
            SplitAmount::Fixed(Money::from_cents(123_450))
        );
    }
}
