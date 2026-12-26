//! Formatting helpers shared by table cells and the details pane.

use unis_core::parse_install_date;

/// Format a size stored in kilobytes as `KB`, `MB`, `GB`, or `TB`.
pub fn format_size_kb(size_kb: u64) -> String {
    if size_kb < 1024 {
        return format!("{size_kb} KB");
    }
    let mut value = size_kb as f64 / 1024.0;
    let units = ["MB", "GB", "TB"];
    let mut unit = units[0];
    for next in units.iter().skip(1) {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    let rounded = (value * 10.0).round() / 10.0;
    if (rounded - rounded.trunc()).abs() < f64::EPSILON {
        format!("{rounded:.0} {unit}")
    } else {
        format!("{rounded:.1} {unit}")
    }
}

/// Format a byte count as `B`, `KB`, `MB`, `GB`, or `TB`.
pub fn format_size_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let units = ["KB", "MB", "GB", "TB"];
    let mut unit = units[0];
    for next in units.iter().skip(1) {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    let rounded = (value * 10.0).round() / 10.0;
    if (rounded - rounded.trunc()).abs() < f64::EPSILON {
        format!("{rounded:.0} {unit}")
    } else {
        format!("{rounded:.1} {unit}")
    }
}

/// Format a registry install date as `YYYY-MM-DD`, leaving other values intact.
pub fn format_install_date(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(parsed) = parse_install_date(trimmed) {
        return Some(format!(
            "{:04}-{:02}-{:02}",
            parsed / 10_000,
            (parsed / 100) % 100,
            parsed % 100
        ));
    }
    Some(trimmed.to_string())
}

/// Format Unix seconds as `YYYY-MM-DD HH:MM` in local time.
pub fn format_local_timestamp(unix_seconds: u64, utc_offset_seconds: i64) -> String {
    let shifted = unix_seconds as i64 + utc_offset_seconds;
    let days = shifted.div_euclid(86_400);
    let seconds_of_day = shifted.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = shifted_month + if shifted_month < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes_with_readable_units() {
        assert_eq!(format_size_kb(0), "0 KB");
        assert_eq!(format_size_kb(512), "512 KB");
        assert_eq!(format_size_kb(1024), "1 MB");
        assert_eq!(format_size_kb(1536), "1.5 MB");
        assert_eq!(format_size_kb(1024 * 1024), "1 GB");
        assert_eq!(format_size_kb(2 * 1024 * 1024 + 512 * 1024), "2.5 GB");
    }

    #[test]
    fn formats_byte_sizes_with_readable_units() {
        assert_eq!(format_size_bytes(0), "0 B");
        assert_eq!(format_size_bytes(512), "512 B");
        assert_eq!(format_size_bytes(1023), "1023 B");
        assert_eq!(format_size_bytes(1024), "1 KB");
        assert_eq!(format_size_bytes(1536), "1.5 KB");
        assert_eq!(format_size_bytes(4096), "4 KB");
        assert_eq!(format_size_bytes(1024 * 1024), "1 MB");
        assert_eq!(format_size_bytes(2 * 1024 * 1024), "2 MB");
    }

    #[test]
    fn formats_install_dates_and_keeps_unknown_shapes() {
        assert_eq!(
            format_install_date("20260102").as_deref(),
            Some("2026-01-02")
        );
        assert_eq!(
            format_install_date("2026-01-02").as_deref(),
            Some("2026-01-02")
        );
        assert_eq!(format_install_date("sometime").as_deref(), Some("sometime"));
        assert_eq!(format_install_date("  "), None);
    }

    #[test]
    fn formats_local_timestamps_for_history() {
        // 2023-11-14 22:13:20 UTC
        assert_eq!(format_local_timestamp(1_700_000_000, 0), "2023-11-14 22:13");
        assert_eq!(
            format_local_timestamp(1_700_000_000, 8 * 3_600),
            "2023-11-15 06:13"
        );
        assert_eq!(
            format_local_timestamp(1_700_000_000, -5 * 3_600),
            "2023-11-14 17:13"
        );
        assert_eq!(format_local_timestamp(0, 0), "1970-01-01 00:00");
        assert_eq!(format_local_timestamp(1_709_164_800, 0), "2024-02-29 00:00");
    }
}
