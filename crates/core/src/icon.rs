//! Parse the icon references stored in uninstall entries.

use std::path::PathBuf;

/// A file plus the icon index or resource identifier inside it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IconLocation {
    pub path: PathBuf,
    pub index: i32,
}

/// Parse a registry or MSI `DisplayIcon` value.
///
/// Supported forms include `C:\App\app.exe`, `"C:\App\app.exe",0`,
/// `C:\App\app.exe,-101`, `@C:\App\app.exe,-101`, and `.ico` paths.
pub fn parse_icon_location(value: &str) -> Option<IconLocation> {
    let trimmed = value.trim();
    let trimmed = trimmed.strip_prefix('@').unwrap_or(trimmed).trim_start();
    if trimmed.is_empty() {
        return None;
    }

    let (path, index) = if let Some(after_quote) = trimmed.strip_prefix('"') {
        let end = after_quote.find('"')?;
        let path = &after_quote[..end];
        let rest = after_quote[end + 1..].trim();
        let index = if rest.is_empty() {
            0
        } else {
            let value = rest.strip_prefix(',')?.trim();
            value.parse::<i32>().ok()?
        };
        (path, index)
    } else if let Some((path, suffix)) = trimmed.rsplit_once(',') {
        match suffix.trim().parse::<i32>() {
            Ok(index) if !path.trim().is_empty() => (path.trim(), index),
            _ => (trimmed, 0),
        }
    } else {
        (trimmed, 0)
    };

    let path = path.trim();
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    Some(IconLocation {
        path: PathBuf::from(path),
        index,
    })
}

/// Expand `%NAME%` variables using the supplied lookup.
///
/// Unknown or unterminated variables stay as written so callers never lose
/// part of a path.
pub fn expand_environment_variables(
    value: &str,
    lookup: impl Fn(&str) -> Option<String>,
) -> String {
    let mut result = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('%') {
        result.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            if !name.is_empty()
                && let Some(replacement) = lookup(name)
            {
                result.push_str(&replacement);
                rest = &after[end + 1..];
                continue;
            }
        }
        result.push('%');
        rest = after;
    }
    result.push_str(rest);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_display_icon_shapes() {
        assert_eq!(
            parse_icon_location(r"C:\Program Files\Contoso\app.exe"),
            Some(IconLocation {
                path: PathBuf::from(r"C:\Program Files\Contoso\app.exe"),
                index: 0,
            })
        );
        assert_eq!(
            parse_icon_location(r#""C:\Program Files\Contoso\app.exe",0"#),
            Some(IconLocation {
                path: PathBuf::from(r"C:\Program Files\Contoso\app.exe"),
                index: 0,
            })
        );
        assert_eq!(
            parse_icon_location(r"C:\Program Files\Contoso\app.exe,-101"),
            Some(IconLocation {
                path: PathBuf::from(r"C:\Program Files\Contoso\app.exe"),
                index: -101,
            })
        );
        assert_eq!(
            parse_icon_location(r"@C:\Program Files\Contoso\app.exe,-128"),
            Some(IconLocation {
                path: PathBuf::from(r"C:\Program Files\Contoso\app.exe"),
                index: -128,
            })
        );
    }

    #[test]
    fn keeps_commas_inside_paths_without_an_index() {
        assert_eq!(
            parse_icon_location(r"C:\Contoso, Inc\app.exe"),
            Some(IconLocation {
                path: PathBuf::from(r"C:\Contoso, Inc\app.exe"),
                index: 0,
            })
        );
        assert_eq!(
            parse_icon_location(r#""C:\Contoso, Inc\app.exe", 2"#),
            Some(IconLocation {
                path: PathBuf::from(r"C:\Contoso, Inc\app.exe"),
                index: 2,
            })
        );
    }

    #[test]
    fn rejects_empty_and_malformed_values() {
        assert_eq!(parse_icon_location(""), None);
        assert_eq!(parse_icon_location("   "), None);
        assert_eq!(parse_icon_location("@"), None);
        assert_eq!(parse_icon_location(r#""C:\Contoso\app.exe"#), None);
        assert_eq!(parse_icon_location(r#""C:\Contoso\app.exe",abc"#), None);
        assert_eq!(parse_icon_location(r#""C:\Contoso\app.exe" extra"#), None);
    }

    #[test]
    fn expands_known_environment_variables_and_keeps_others() {
        let expanded =
            expand_environment_variables(r"%ProgramFiles%\Contoso\%MISSING%\app.exe", |name| {
                match name {
                    "ProgramFiles" => Some(r"C:\Program Files".to_string()),
                    _ => None,
                }
            });
        assert_eq!(expanded, r"C:\Program Files\Contoso\%MISSING%\app.exe");
        assert_eq!(
            expand_environment_variables("%Contoso%\\app.exe", |_| None),
            r"%Contoso%\app.exe"
        );
        assert_eq!(
            expand_environment_variables("100% ready", |_| Some("unused".to_string())),
            "100% ready"
        );
    }
}
