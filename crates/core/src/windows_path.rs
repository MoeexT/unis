//! Lexical normalization and containment checks for Windows paths.
//!
//! These helpers never touch the filesystem. They reject ambiguous spellings
//! such as parent traversal, alternate data streams, trailing dots and reserved
//! device names so that one logical location has one comparable key.

use std::fmt;
use std::path::Path;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Why a Windows path could not be normalized safely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsPathError {
    Empty,
    NotAbsolute,
    NonUnicode,
    NonCanonicalComponent,
    ParentTraversal,
    InvalidComponent,
    UnsupportedNamespace,
}

impl fmt::Display for WindowsPathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "the path is empty",
            Self::NotAbsolute => "the path is not an absolute drive or UNC path",
            Self::NonUnicode => "the path is not valid Unicode",
            Self::NonCanonicalComponent => "the path contains a dot component",
            Self::ParentTraversal => "the path contains a parent traversal component",
            Self::InvalidComponent => "the path contains an unsupported Windows component",
            Self::UnsupportedNamespace => "the path uses an unsupported Windows namespace",
        })
    }
}

impl std::error::Error for WindowsPathError {}

/// A canonical, case-folded Windows path key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NormalizedPath(String);

impl NormalizedPath {
    /// Normalize an absolute drive or UNC path without resolving links on disk.
    pub fn parse(path: &Path) -> Result<Self, WindowsPathError> {
        let text = path.to_str().ok_or(WindowsPathError::NonUnicode)?;
        Self::parse_str(text)
    }

    /// Normalize an absolute drive or UNC path from text.
    pub fn parse_str(value: &str) -> Result<Self, WindowsPathError> {
        if value.is_empty() {
            return Err(WindowsPathError::Empty);
        }
        if value.contains('\0') {
            return Err(WindowsPathError::InvalidComponent);
        }

        let replaced = value.replace('/', "\\");
        let text = if let Some(rest) = replaced.strip_prefix(r"\\?\") {
            if rest.len() >= 4 && rest[..4].eq_ignore_ascii_case("UNC\\") {
                format!(r"\\{}", &rest[4..])
            } else if is_drive_absolute(rest) {
                rest.to_string()
            } else {
                return Err(WindowsPathError::UnsupportedNamespace);
            }
        } else if replaced.starts_with(r"\\.\") {
            return Err(WindowsPathError::UnsupportedNamespace);
        } else {
            replaced
        };

        if let Some(rest) = text.strip_prefix(r"\\") {
            let components = parse_components(rest)?;
            if components.len() < 2 {
                return Err(WindowsPathError::NotAbsolute);
            }
            return Ok(Self(format!(r"\\{}", components.join("\\"))));
        }

        if !is_drive_absolute(&text) {
            return Err(WindowsPathError::NotAbsolute);
        }
        let drive = char::from(text.as_bytes()[0]).to_ascii_lowercase();
        let components = parse_components(&text[3..])?;
        if components.is_empty() {
            Ok(Self(format!(r"{drive}:\")))
        } else {
            Ok(Self(format!(r"{drive}:\{}", components.join("\\"))))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether this path is a drive root or the root of a UNC share.
    pub fn is_filesystem_root(&self) -> bool {
        if self.0.starts_with(r"\\") {
            return self.0[2..].matches('\\').count() == 1;
        }
        self.0.len() == 3 && self.0.as_bytes()[1] == b':' && self.0.ends_with('\\')
    }

    /// Whether this path equals `other` or is one of its ancestors.
    pub fn is_same_or_ancestor_of(&self, other: &Self) -> bool {
        if self == other {
            return true;
        }
        if self.0.ends_with('\\') {
            return other.0.starts_with(&self.0);
        }
        other.0.len() > self.0.len()
            && other.0.starts_with(&self.0)
            && other.0.as_bytes()[self.0.len()] == b'\\'
    }

    /// Whether this path is a strict ancestor of `other`.
    pub fn is_strict_ancestor_of(&self, other: &Self) -> bool {
        self != other && self.is_same_or_ancestor_of(other)
    }

    pub fn file_name(&self) -> Option<&str> {
        if self.is_filesystem_root() {
            return None;
        }
        self.0.rsplit('\\').next().filter(|name| !name.is_empty())
    }

    pub(crate) fn descendant_lower_bound(&self) -> Self {
        Self(format!("{}\\", self.0))
    }
}

impl fmt::Display for NormalizedPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Serialize for NormalizedPath {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for NormalizedPath {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse_str(&value).map_err(serde::de::Error::custom)
    }
}

fn is_drive_absolute(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

fn parse_components(value: &str) -> Result<Vec<String>, WindowsPathError> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    let mut components = Vec::new();
    for component in value.split('\\').filter(|part| !part.is_empty()) {
        validate_component(component)?;
        components.push(component.to_lowercase());
    }
    Ok(components)
}

fn validate_component(component: &str) -> Result<(), WindowsPathError> {
    if component == "." {
        return Err(WindowsPathError::NonCanonicalComponent);
    }
    if component == ".." {
        return Err(WindowsPathError::ParentTraversal);
    }
    if component.ends_with([' ', '.']) {
        return Err(WindowsPathError::InvalidComponent);
    }
    if component.chars().any(|character| {
        character.is_control() || matches!(character, '<' | '>' | '"' | '|' | '?' | '*' | ':')
    }) {
        return Err(WindowsPathError::InvalidComponent);
    }
    if component.encode_utf16().count() > 255 || is_reserved_device_name(component) {
        return Err(WindowsPathError::InvalidComponent);
    }
    Ok(())
}

fn is_reserved_device_name(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or(component);
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && matches!(upper.as_bytes()[3], b'1'..=b'9'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalized(value: &str) -> NormalizedPath {
        NormalizedPath::parse_str(value).expect("valid path")
    }

    #[test]
    fn normalizes_case_separators_and_trailing_separators() {
        let path = normalized(r"C:/Program Files/Contoso/App/");

        assert_eq!(path.as_str(), r"c:\program files\contoso\app");
        assert!(!path.is_filesystem_root());
        assert_eq!(path.file_name(), Some("app"));
    }

    #[test]
    fn checks_ancestors_only_at_component_boundaries() {
        let root = normalized(r"C:\Program Files\Contoso");
        let child = normalized(r"c:\program files\contoso\cache\data.bin");
        let sibling = normalized(r"C:\Program Files\Contoso Backup");

        assert!(root.is_same_or_ancestor_of(&root));
        assert!(root.is_same_or_ancestor_of(&child));
        assert!(root.is_strict_ancestor_of(&child));
        assert!(!root.is_same_or_ancestor_of(&sibling));
        assert!(!child.is_same_or_ancestor_of(&root));
    }

    #[test]
    fn recognizes_drive_and_unc_roots() {
        assert!(normalized(r"C:\").is_filesystem_root());
        assert!(normalized(r"\\server\share").is_filesystem_root());
        assert!(!normalized(r"C:\Apps").is_filesystem_root());
        assert!(!normalized(r"\\server\share\Apps").is_filesystem_root());
        assert_eq!(normalized(r"C:\").as_str(), r"c:\");
    }

    #[test]
    fn handles_extended_paths() {
        assert_eq!(
            normalized(r"\\?\C:\Apps\Contoso").as_str(),
            r"c:\apps\contoso"
        );
        assert_eq!(
            normalized(r"\\?\UNC\Server\Share\Contoso").as_str(),
            r"\\server\share\contoso"
        );
        assert_eq!(
            NormalizedPath::parse_str(r"\\.\pipe\unis"),
            Err(WindowsPathError::UnsupportedNamespace)
        );
        assert_eq!(
            NormalizedPath::parse_str(r"\\?\Volume{01234567-0000-0000-0000-000000000000}\App"),
            Err(WindowsPathError::UnsupportedNamespace)
        );
    }

    #[test]
    fn rejects_ambiguous_or_relative_paths() {
        let cases = [
            ("", WindowsPathError::Empty),
            (r"relative\path", WindowsPathError::NotAbsolute),
            (r"\rooted\path", WindowsPathError::NotAbsolute),
            (r"C:relative", WindowsPathError::NotAbsolute),
            (r"C:\Apps\..\Windows", WindowsPathError::ParentTraversal),
            (
                r"C:\Apps\.\Contoso",
                WindowsPathError::NonCanonicalComponent,
            ),
            (
                r"C:\Apps\Contoso:stream",
                WindowsPathError::InvalidComponent,
            ),
            (r"C:\Apps\Contoso.", WindowsPathError::InvalidComponent),
            (r"C:\Apps\Contoso ", WindowsPathError::InvalidComponent),
            (r"C:\Apps\CON", WindowsPathError::InvalidComponent),
            (r"C:\Apps\LPT1.txt", WindowsPathError::InvalidComponent),
            (r"C:\Apps\wild*card", WindowsPathError::InvalidComponent),
        ];

        for (path, expected) in cases {
            assert_eq!(NormalizedPath::parse_str(path), Err(expected), "{path:?}");
        }
    }
}
