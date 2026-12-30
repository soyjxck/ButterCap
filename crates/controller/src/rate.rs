pub const MIN: u32 = 10_000;
pub const MAX: u32 = 1_000_000;

pub fn format_rate(value: u32) -> String {
    let (whole, frac) = (value / 1000, value % 1000);
    if frac == 0 {
        return whole.to_string();
    }
    format!("{whole}.{frac:03}")
        .trim_end_matches('0')
        .to_owned()
}

/// Parse the exact thousandths, including decimal commas, without float rounding.
pub fn parse_rate(s: &str) -> Option<u32> {
    let s = s.trim();
    let (whole, fraction) = match s.split_once(['.', ',']) {
        Some((w, f)) if (1..=3).contains(&f.len()) && f.bytes().all(|c| c.is_ascii_digit()) => {
            (w, f.parse::<u32>().ok()? * 10u32.pow(3 - f.len() as u32))
        }
        Some(_) => return None,
        None => (s, 0),
    };
    if whole.is_empty() || !whole.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let rate = whole
        .parse::<u32>()
        .ok()?
        .checked_mul(1000)?
        .checked_add(fraction)?;
    (MIN..=MAX).contains(&rate).then_some(rate)
}

pub fn period_ms(value: u32) -> f64 {
    if value == 0 {
        0.0
    } else {
        1_000_000.0 / f64::from(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_decimal_rates() {
        for rate in [MIN, 23_976, 30_000, 59_940, 60_001, 117_000, 999_999, MAX] {
            assert_eq!(parse_rate(&format_rate(rate)), Some(rate));
        }
        assert_eq!(parse_rate(" 59,940 "), Some(59_940));
        assert_eq!(format_rate(117_250), "117.25");
        assert_eq!(format_rate(0), "0");
        assert!((period_ms(117_000) - 8.5470085).abs() < 0.000001);
        assert_eq!(period_ms(0), 0.0);
    }

    #[test]
    fn rejects_invalid_rates() {
        for bad in [
            "",
            "  ",
            "0",
            "-1",
            "10.",
            "+60",
            "59.9400",
            ".123",
            "10,",
            "9.999",
            "1000.001",
            "1,000",
            "1e2",
            "NaN",
            "12 3",
            "60 Hz",
            "1,2.3",
            "4294967295",
            "4294967.999",
            "９０",
            "60.0_1",
        ] {
            assert_eq!(parse_rate(bad), None, "{bad}");
        }
    }
}
