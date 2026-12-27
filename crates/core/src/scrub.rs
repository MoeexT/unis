//! Pure log and diagnostic report redaction (usernames, machine names, user paths, secrets).

use serde::{Deserialize, Serialize};

/// Local identity tokens scrubbed from logs and diagnostic reports before writing or sharing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScrubContext {
    pub user_profile: Option<String>,
    pub username: Option<String>,
    pub computer_name: Option<String>,
}

impl ScrubContext {
    /// Capture local identity tokens from the current environment.
    pub fn from_env() -> Self {
        Self {
            user_profile: std::env::var("USERPROFILE")
                .or_else(|_| std::env::var("HOME"))
                .ok()
                .filter(|v| !v.trim().is_empty()),
            username: std::env::var("USERNAME")
                .or_else(|_| std::env::var("USER"))
                .ok()
                .filter(|v| !v.trim().is_empty()),
            computer_name: std::env::var("COMPUTERNAME")
                .or_else(|_| std::env::var("HOSTNAME"))
                .ok()
                .filter(|v| !v.trim().is_empty()),
        }
    }
}

/// Scrub personal paths, account names, computer names, and common secret tokens from `input`.
pub fn scrub_sensitive_text(input: &str, ctx: &ScrubContext) -> String {
    let mut out = input.to_string();

    if let Some(profile) = ctx
        .user_profile
        .as_deref()
        .map(str::trim)
        .filter(|s| s.len() >= 3)
    {
        out = replace_case_insensitive(&out, profile, "<userprofile>");
        let forward = profile.replace('\\', "/");
        if forward != profile {
            out = replace_case_insensitive(&out, &forward, "<userprofile>");
        }
    }

    // Generic `C:\Users\<name>\` scrubbing even if USERPROFILE wasn't set or differs.
    out = scrub_windows_users_segment(&out);

    if let Some(pc) = ctx
        .computer_name
        .as_deref()
        .map(str::trim)
        .filter(|s| s.len() >= 3)
    {
        out = replace_token_case_insensitive(&out, pc, "<pc>");
    }

    if let Some(user) = ctx
        .username
        .as_deref()
        .map(str::trim)
        .filter(|s| s.len() >= 3)
    {
        out = replace_token_case_insensitive(&out, user, "<user>");
    }

    scrub_secret_assignments(&out)
}

fn replace_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    let lower_hay = haystack.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    if !lower_hay.contains(&lower_needle) {
        return haystack.to_string();
    }
    let mut result = String::with_capacity(haystack.len());
    let mut cursor = 0;
    while let Some(pos) = lower_hay[cursor..].find(&lower_needle) {
        let start = cursor + pos;
        let end = start + needle.len();
        result.push_str(&haystack[cursor..start]);
        result.push_str(replacement);
        cursor = end;
    }
    result.push_str(&haystack[cursor..]);
    result
}

fn replace_token_case_insensitive(haystack: &str, token: &str, replacement: &str) -> String {
    if token.is_empty() {
        return haystack.to_string();
    }
    let lower_hay = haystack.to_ascii_lowercase();
    let lower_tok = token.to_ascii_lowercase();
    let bytes = haystack.as_bytes();
    let mut result = String::with_capacity(haystack.len());
    let mut cursor = 0;
    while let Some(pos) = lower_hay[cursor..].find(&lower_tok) {
        let start = cursor + pos;
        let end = start + token.len();
        let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            result.push_str(&haystack[cursor..start]);
            result.push_str(replacement);
        } else {
            result.push_str(&haystack[cursor..end]);
        }
        cursor = end;
    }
    result.push_str(&haystack[cursor..]);
    result
}

fn scrub_windows_users_segment(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut result = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(pos) = lower[cursor..].find("\\users\\") {
        let seg_start = cursor + pos + "\\users\\".len();
        result.push_str(&input[cursor..seg_start]);
        let rest = &input[seg_start..];
        let end_rel = rest
            .find(['\\', '/', '"', '\'', ' ', '\t', '\r', '\n', ';', ','])
            .unwrap_or(rest.len());
        let candidate = &rest[..end_rel];
        if candidate.is_empty()
            || candidate.eq_ignore_ascii_case("public")
            || candidate.eq_ignore_ascii_case("default")
            || candidate.eq_ignore_ascii_case("<user>")
        {
            result.push_str(candidate);
        } else {
            result.push_str("<user>");
        }
        cursor = seg_start + end_rel;
    }
    result.push_str(&input[cursor..]);
    result
}

fn scrub_secret_assignments(input: &str) -> String {
    let mut lines = Vec::new();
    for line in input.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("bearer ")
            || lower.contains("authorization:")
            || lower.contains("password=")
            || lower.contains("token=")
            || lower.contains("secret=")
        {
            lines.push("<redacted-secret-line>".to_string());
        } else {
            lines.push(line.to_string());
        }
    }
    let mut joined = lines.join("\n");
    if input.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_user_profile_username_computer_name_and_secrets() {
        let ctx = ScrubContext {
            user_profile: Some(r"C:\Users\AliceDev".to_string()),
            username: Some("AliceDev".to_string()),
            computer_name: Some("CONTOSO-WS01".to_string()),
        };
        let raw = "Host CONTOSO-WS01 opened C:\\Users\\AliceDev\\AppData\\Local\\unis and C:\\Users\\Bob\\file.txt\nAuthorization: Bearer abc123\nUser: AliceDev";
        let scrubbed = scrub_sensitive_text(raw, &ctx);
        assert!(!scrubbed.contains("AliceDev"), "{scrubbed}");
        assert!(!scrubbed.contains("CONTOSO-WS01"), "{scrubbed}");
        assert!(!scrubbed.contains("Bob"), "{scrubbed}");
        assert!(!scrubbed.contains("abc123"), "{scrubbed}");
        assert!(scrubbed.contains("<userprofile>"));
        assert!(scrubbed.contains("<pc>"));
        assert!(scrubbed.contains("<redacted-secret-line>"));
    }
}
