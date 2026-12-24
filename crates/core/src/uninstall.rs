//! Parse Windows `UninstallString` and `QuietUninstallString` values.
//!
//! The parser is intentionally conservative: it recognises the two shapes that
//! uninstall entries actually use (an executable command line and an
//! `msiexec` command line) and keeps the remaining arguments in order. It does
//! not expand environment variables or shell syntax.

/// A parsed uninstall command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UninstallCommand {
    Msi {
        action: MsiAction,
        /// Product code or package path that followed `/I` or `/X`.
        target: Option<String>,
        /// Other arguments (for example `/qn`, `/norestart`).
        extra_args: Vec<String>,
    },
    Exe {
        program: String,
        args: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsiAction {
    Install,
    Uninstall,
    Unknown,
}

impl UninstallCommand {
    /// Whether the command runs `msiexec`.
    pub fn is_msi(&self) -> bool {
        matches!(self, Self::Msi { .. })
    }

    /// Product code in braces, when this is an MSI command with a product code target.
    pub fn product_code(&self) -> Option<&str> {
        match self {
            Self::Msi { target, .. } => target.as_deref().filter(|t| is_product_code(t)),
            Self::Exe { .. } => None,
        }
    }
}

/// Parse an uninstall command line. Returns `None` for an empty or whitespace-only value.
pub fn parse(command_line: &str) -> Option<UninstallCommand> {
    let line = command_line.trim();
    if line.is_empty() {
        return None;
    }

    let (program, rest) = split_program(line)?;
    let args = tokenize_args(rest);

    if is_msiexec(&program) {
        Some(parse_msi_args(&args))
    } else {
        Some(UninstallCommand::Exe { program, args })
    }
}

/// Whether a target looks like an MSI product code (`{...}`).
pub fn is_product_code(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.len() > 2 && trimmed.starts_with('{') && trimmed.ends_with('}')
}

fn is_msiexec(program: &str) -> bool {
    // Windows paths use backslashes; split on both separators so this logic
    // behaves the same when tests run on non-Windows hosts.
    let name = program.rsplit(['\\', '/']).next().unwrap_or(program);
    name.eq_ignore_ascii_case("msiexec") || name.eq_ignore_ascii_case("msiexec.exe")
}

fn parse_msi_args(args: &[String]) -> UninstallCommand {
    let mut action = MsiAction::Unknown;
    let mut target = None;
    let mut extra_args = Vec::new();
    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];
        if action == MsiAction::Unknown
            && arg.len() >= 2
            && arg.starts_with('/')
            && matches!(arg.as_bytes()[1], b'i' | b'I' | b'x' | b'X')
        {
            action = if matches!(arg.as_bytes()[1], b'x' | b'X') {
                MsiAction::Uninstall
            } else {
                MsiAction::Install
            };

            let attached = &arg[2..];
            if attached.is_empty() {
                if let Some(next) = args.get(index + 1) {
                    target = Some(next.clone());
                    index += 1;
                }
            } else {
                target = Some(attached.to_string());
            }
        } else {
            extra_args.push(arg.clone());
        }
        index += 1;
    }

    UninstallCommand::Msi {
        action,
        target,
        extra_args,
    }
}

/// Split a command line into the program and the remaining arguments.
fn split_program(line: &str) -> Option<(String, &str)> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }

    if let Some(rest) = line.strip_prefix('"') {
        let end = rest.find('"')?;
        let program = rest[..end].to_string();
        if program.is_empty() {
            return None;
        }
        return Some((program, rest[end + 1..].trim_start()));
    }

    // Unquoted paths may contain spaces (Program Files). Prefer the first
    // `.exe` boundary that is followed by whitespace or the end of the line.
    let lower = line.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(found) = lower[search_from..].find(".exe") {
        let end = search_from + found + 4;
        let boundary = line[end..].chars().next();
        if boundary.is_none_or(char::is_whitespace) {
            return Some((line[..end].to_string(), line[end..].trim_start()));
        }
        search_from = end;
    }

    match line.find(char::is_whitespace) {
        Some(index) => Some((line[..index].to_string(), line[index..].trim_start())),
        None => Some((line.to_string(), "")),
    }
}

/// Split arguments, stripping quotes and keeping quoted whitespace inside one token.
fn tokenize_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in input.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe(program: &str, args: &[&str]) -> UninstallCommand {
        UninstallCommand::Exe {
            program: program.to_string(),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
        }
    }

    #[test]
    fn quoted_program_with_arguments() {
        let parsed = parse(r#""C:\Program Files\Contoso\unins000.exe" /S /NORESTART"#);
        assert_eq!(
            parsed,
            Some(exe(
                r"C:\Program Files\Contoso\unins000.exe",
                &["/S", "/NORESTART"]
            ))
        );
    }

    #[test]
    fn unquoted_program_in_program_files() {
        let parsed = parse(r"C:\Program Files\Contoso App\uninstall.exe --mode unattended");
        assert_eq!(
            parsed,
            Some(exe(
                r"C:\Program Files\Contoso App\uninstall.exe",
                &["--mode", "unattended"]
            ))
        );
    }

    #[test]
    fn quoted_program_without_arguments() {
        let parsed = parse(r#""C:\Program Files\Contoso\unins000.exe""#);
        assert_eq!(
            parsed,
            Some(exe(r"C:\Program Files\Contoso\unins000.exe", &[]))
        );
    }

    #[test]
    fn empty_or_whitespace_is_none() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("   "), None);
    }

    #[test]
    fn msiexec_product_code_after_option() {
        let parsed = parse(r#"MsiExec.exe /I{90160000-0001-0409-1000-0000000FF1CE}"#);
        assert_eq!(
            parsed,
            Some(UninstallCommand::Msi {
                action: MsiAction::Install,
                target: Some("{90160000-0001-0409-1000-0000000FF1CE}".to_string()),
                extra_args: vec![],
            })
        );
    }

    #[test]
    fn msiexec_quoted_product_code_with_extra_arguments() {
        let parsed =
            parse(r#"MsiExec.exe /x "{90160000-0001-0409-1000-0000000FF1CE}" /qn /norestart"#);
        assert_eq!(
            parsed,
            Some(UninstallCommand::Msi {
                action: MsiAction::Uninstall,
                target: Some("{90160000-0001-0409-1000-0000000FF1CE}".to_string()),
                extra_args: vec!["/qn".to_string(), "/norestart".to_string()],
            })
        );
    }

    #[test]
    fn msiexec_with_full_path_and_lowercase_option() {
        let parsed = parse(
            r#"C:\Windows\System32\msiexec.exe /i {ABCDEF01-2345-6789-ABCD-EF0123456789} /qb"#,
        );
        assert_eq!(
            parsed,
            Some(UninstallCommand::Msi {
                action: MsiAction::Install,
                target: Some("{ABCDEF01-2345-6789-ABCD-EF0123456789}".to_string()),
                extra_args: vec!["/qb".to_string()],
            })
        );
    }

    #[test]
    fn msiexec_attached_quoted_package_path() {
        let parsed = parse(r#"msiexec /i"C:\Temp\Contoso App.msi" /qn"#);
        assert_eq!(
            parsed,
            Some(UninstallCommand::Msi {
                action: MsiAction::Install,
                target: Some(r"C:\Temp\Contoso App.msi".to_string()),
                extra_args: vec!["/qn".to_string()],
            })
        );
    }

    #[test]
    fn product_code_helper_requires_braces() {
        let guid = UninstallCommand::Msi {
            action: MsiAction::Uninstall,
            target: Some("{ABCDEF01-2345-6789-ABCD-EF0123456789}".to_string()),
            extra_args: vec![],
        };
        assert_eq!(
            guid.product_code(),
            Some("{ABCDEF01-2345-6789-ABCD-EF0123456789}")
        );
        assert!(guid.is_msi());

        let package = UninstallCommand::Msi {
            action: MsiAction::Install,
            target: Some(r"C:\Temp\Contoso.msi".to_string()),
            extra_args: vec![],
        };
        assert_eq!(package.product_code(), None);
    }

    #[test]
    fn exe_command_is_not_msi() {
        let parsed = parse(r#""C:\Contoso\unins000.exe""#).expect("command");
        assert!(!parsed.is_msi());
        assert_eq!(parsed.product_code(), None);
    }

    #[test]
    fn unquoted_program_without_extension_falls_back_to_first_token() {
        let parsed = parse("uninstall-tool --quiet");
        assert_eq!(parsed, Some(exe("uninstall-tool", &["--quiet"])));
    }
}
