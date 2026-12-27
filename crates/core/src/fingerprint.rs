//! Read-only installer engine fingerprinting and allow-listed silent-switch hints.
//!
//! Recognizes common Windows installer frameworks from bounded PE byte slices without
//! executing the binary. Elevated helpers MUST independently verify the fingerprint and
//! validate arguments against [`allowlisted_silent_args`].

use serde::{Deserialize, Serialize};

/// Known Windows installer engine families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstallerEngine {
    Nsis,
    InnoSetup,
    WixBurn,
    InstallShield,
    Squirrel,
}

impl InstallerEngine {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Nsis => "NSIS",
            Self::InnoSetup => "Inno Setup",
            Self::WixBurn => "WiX Burn",
            Self::InstallShield => "InstallShield",
            Self::Squirrel => "Squirrel",
        }
    }

    /// The strict allow-listed silent-uninstall arguments for this engine.
    pub fn allowlisted_silent_args(self) -> &'static [&'static str] {
        match self {
            Self::Nsis => &["/S"],
            Self::InnoSetup => &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"],
            Self::WixBurn => &["/uninstall", "/quiet", "/norestart"],
            Self::InstallShield => &["/s"],
            Self::Squirrel => &["--uninstall", "-s"],
        }
    }
}

/// Confidence level of an installer fingerprint match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FingerprintConfidence {
    /// Explicit binary header / magic signature matched.
    High,
    /// Secondary string or filename convention matched.
    Medium,
}

/// Opt-in silent-uninstall hint inferred from an EXE uninstaller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SilentHint {
    pub engine: InstallerEngine,
    pub confidence: FingerprintConfidence,
    pub args: Vec<String>,
}

impl SilentHint {
    pub fn args_preview(&self) -> String {
        self.args.join(" ")
    }
}

/// Inspect raw bytes sampled from a PE executable (header + overlay/version strings)
/// to recognize known installer frameworks without running the binary.
pub fn fingerprint_pe_bytes(bytes: &[u8], file_name: Option<&str>) -> Option<SilentHint> {
    if bytes.is_empty() {
        return None;
    }

    // 1. NSIS: `NullsoftInst` magic or `Nullsoft.NSIS.exehead`
    if contains_ascii(bytes, b"NullsoftInst") || contains_ascii(bytes, b"Nullsoft.NSIS.exehead") {
        return Some(hint(InstallerEngine::Nsis, FingerprintConfidence::High));
    }

    // 2. Inno Setup: `Inno Setup Setup Data` / `Inno Setup Messages` / UTF-16LE `Inno Setup`
    if contains_ascii(bytes, b"Inno Setup Setup Data")
        || contains_ascii(bytes, b"Inno Setup Messages")
        || contains_utf16le(bytes, "Inno Setup")
    {
        return Some(hint(
            InstallerEngine::InnoSetup,
            FingerprintConfidence::High,
        ));
    }

    // 3. WiX Burn: `.wixburn` PE section name or `WixBundle`
    if contains_ascii(bytes, b".wixburn")
        || contains_ascii(bytes, b"WixBundle")
        || contains_utf16le(bytes, "WiX Burn")
    {
        return Some(hint(InstallerEngine::WixBurn, FingerprintConfidence::High));
    }

    // 4. Squirrel.Windows: `Squirrel.Windows` or `Update.exe` + `Squirrel`
    if contains_ascii(bytes, b"Squirrel.Windows")
        || contains_utf16le(bytes, "Squirrel")
        || (file_name.is_some_and(|name| name.eq_ignore_ascii_case("update.exe"))
            && contains_ascii(bytes, b"--uninstall"))
    {
        return Some(hint(InstallerEngine::Squirrel, FingerprintConfidence::High));
    }

    // 5. InstallShield: `InstallShield` + `ISSetup` / `InstallScript`
    if (contains_ascii(bytes, b"InstallShield") || contains_utf16le(bytes, "InstallShield"))
        && (contains_ascii(bytes, b"ISSetup")
            || contains_ascii(bytes, b"InstallScript")
            || contains_ascii(bytes, b"Acresso")
            || contains_ascii(bytes, b"Flexera"))
    {
        return Some(hint(
            InstallerEngine::InstallShield,
            FingerprintConfidence::Medium,
        ));
    }

    None
}

/// Strictly verify that `args` match the allow-listed silent switches for `engine`.
/// Used by elevated helpers so callers can never smuggle arbitrary command-line arguments.
pub fn verify_inferred_silent_args(engine: InstallerEngine, args: &[String]) -> bool {
    let expected = engine.allowlisted_silent_args();
    args.len() == expected.len()
        && args
            .iter()
            .zip(expected.iter())
            .all(|(actual, allowed)| actual == allowed)
}

fn hint(engine: InstallerEngine, confidence: FingerprintConfidence) -> SilentHint {
    SilentHint {
        engine,
        confidence,
        args: engine
            .allowlisted_silent_args()
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
    }
}

fn contains_ascii(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn contains_utf16le(haystack: &[u8], needle: &str) -> bool {
    let encoded: Vec<u8> = needle.encode_utf16().flat_map(u16::to_le_bytes).collect();
    contains_ascii(haystack, &encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_each_supported_installer_engine_and_validates_allowlist() {
        let cases: [(&[u8], Option<&str>, InstallerEngine); 5] = [
            (
                b"MZ...NullsoftInst...footer",
                Some("uninstall.exe"),
                InstallerEngine::Nsis,
            ),
            (
                b"MZ...Inno Setup Setup Data (6.2.0)...",
                Some("unins000.exe"),
                InstallerEngine::InnoSetup,
            ),
            (
                b"MZ....wixburn\0payload",
                Some("setup.exe"),
                InstallerEngine::WixBurn,
            ),
            (
                b"MZ...InstallShield...Flexera Software...",
                Some("setup.exe"),
                InstallerEngine::InstallShield,
            ),
            (
                b"MZ...Squirrel.Windows...",
                Some("Update.exe"),
                InstallerEngine::Squirrel,
            ),
        ];

        for (bytes, name, expected) in cases {
            let result = fingerprint_pe_bytes(bytes, name).expect("engine recognized");
            assert_eq!(result.engine, expected);
            assert!(verify_inferred_silent_args(expected, &result.args));
            assert!(!verify_inferred_silent_args(
                expected,
                &["/S".to_string(), "&& calc.exe".to_string()]
            ));
        }
    }

    #[test]
    fn returns_none_for_unrecognized_binaries() {
        assert!(fingerprint_pe_bytes(b"MZ\x90\x00regular binary", Some("app.exe")).is_none());
        assert!(fingerprint_pe_bytes(&[], None).is_none());
    }
}
