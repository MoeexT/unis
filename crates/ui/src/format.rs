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
}
