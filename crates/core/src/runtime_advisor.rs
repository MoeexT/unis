//! Orphaned shared runtime advisor: pure-Rust PE import-table (`IMAGE_DIRECTORY_ENTRY_IMPORT`)
//! parser, `.runtimeconfig.json` analyzer, and `SharedDLLs` reference correlator.
//!
//! Explicitly labels unreferenced runtimes as **"no static reference found among scanned apps"**
//! (acknowledging dynamic-load and unregistered-tool blind spots). The advisor is read-only
//! and never marks a runtime for removal.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Canonical disclaimer attached to every unreferenced runtime advisory.
pub const RUNTIME_STATIC_DISCLAIMER: &str = "No static reference found among scanned apps. Plugins loaded at runtime, scripts, or unregistered portable tools may still depend on this runtime.";

/// Recognized shared runtime family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeFamily {
    VcRedist2015To2022,
    VcRedist2013,
    VcRedist2012,
    VcRedist2010,
    DotNetModern,
    DotNetFramework,
    JavaRuntime,
}

impl RuntimeFamily {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::VcRedist2015To2022 => "Visual C++ 2015–2022 Redistributable",
            Self::VcRedist2013 => "Visual C++ 2013 Redistributable",
            Self::VcRedist2012 => "Visual C++ 2012 Redistributable",
            Self::VcRedist2010 => "Visual C++ 2010 Redistributable",
            Self::DotNetModern => ".NET Desktop / Core Runtime",
            Self::DotNetFramework => ".NET Framework",
            Self::JavaRuntime => "Java Runtime Environment",
        }
    }
}

/// Advisory status for an installed shared runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeAdvisoryStatus {
    ReferencedByApps,
    NoStaticReferenceFound,
}

/// Advisory record for one installed shared runtime package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeAdvisory {
    pub app_id: String,
    pub runtime_name: String,
    pub family: RuntimeFamily,
    pub status: RuntimeAdvisoryStatus,
    pub referencing_apps: Vec<String>,
    pub shared_dll_ref_count: Option<u32>,
    pub auto_selected: bool,
    pub note: String,
}

/// Map an imported DLL name (case-insensitive) to a recognized shared runtime family.
pub fn classify_imported_dll(dll_name: &str) -> Option<RuntimeFamily> {
    let lower = dll_name.trim().to_ascii_lowercase();
    if lower.starts_with("vcruntime140")
        || lower.starts_with("msvcp140")
        || lower.starts_with("concrt140")
        || lower.starts_with("mfc140")
    {
        Some(RuntimeFamily::VcRedist2015To2022)
    } else if lower.starts_with("msvcr120") || lower.starts_with("msvcp120") {
        Some(RuntimeFamily::VcRedist2013)
    } else if lower.starts_with("msvcr110") || lower.starts_with("msvcp110") {
        Some(RuntimeFamily::VcRedist2012)
    } else if lower.starts_with("msvcr100") || lower.starts_with("msvcp100") {
        Some(RuntimeFamily::VcRedist2010)
    } else if lower == "mscoree.dll" {
        Some(RuntimeFamily::DotNetFramework)
    } else if lower == "hostfxr.dll" || lower == "coreclr.dll" {
        Some(RuntimeFamily::DotNetModern)
    } else if lower == "jvm.dll" {
        Some(RuntimeFamily::JavaRuntime)
    } else {
        None
    }
}

/// Classify an installed app display name as a known shared runtime package (if it is one).
pub fn classify_installed_runtime_name(app_name: &str) -> Option<RuntimeFamily> {
    let lower = app_name.to_ascii_lowercase();
    if lower.contains("visual c++") && lower.contains("redistributable") {
        if lower.contains("2015")
            || lower.contains("2017")
            || lower.contains("2019")
            || lower.contains("2022")
        {
            return Some(RuntimeFamily::VcRedist2015To2022);
        }
        if lower.contains("2013") {
            return Some(RuntimeFamily::VcRedist2013);
        }
        if lower.contains("2012") {
            return Some(RuntimeFamily::VcRedist2012);
        }
        if lower.contains("2010") {
            return Some(RuntimeFamily::VcRedist2010);
        }
    }
    if lower.contains(".net framework") {
        return Some(RuntimeFamily::DotNetFramework);
    }
    if (lower.contains(".net") || lower.contains("asp.net core"))
        && (lower.contains("runtime")
            || lower.contains("desktop runtime")
            || lower.contains("shared framework"))
    {
        return Some(RuntimeFamily::DotNetModern);
    }
    if lower.contains("java") {
        if lower.contains("development kit") || lower.contains("jdk") {
            return None;
        }
        if lower.contains("runtime")
            || lower.contains("jre")
            || lower.contains("update")
            || lower.contains("platform se")
        {
            return Some(RuntimeFamily::JavaRuntime);
        }
    }
    None
}

/// Parse a `.NET` `*.runtimeconfig.json` document to extract referenced runtime families.
pub fn parse_runtimeconfig_json(raw: &str) -> Vec<RuntimeFamily> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    if let Some(opts) = val.get("runtimeOptions") {
        let has_fw = opts.get("framework").is_some()
            || opts
                .get("frameworks")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|a| !a.is_empty());
        if has_fw {
            found.push(RuntimeFamily::DotNetModern);
        }
    }
    found
}

/// Pure-Rust, bounds-checked PE32 / PE32+ `IMAGE_DIRECTORY_ENTRY_IMPORT` parser.
/// Returns the imported DLL names (lowercase, deduplicated) without executing or loading the binary.
pub fn parse_pe_imported_dlls(bytes: &[u8]) -> Vec<String> {
    if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" {
        return Vec::new();
    }
    let pe_off = u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]]) as usize;
    if pe_off.saturating_add(24) > bytes.len() || &bytes[pe_off..pe_off + 4] != b"PE\0\0" {
        return Vec::new();
    }

    let num_sections = u16::from_le_bytes([bytes[pe_off + 6], bytes[pe_off + 7]]) as usize;
    let opt_size = u16::from_le_bytes([bytes[pe_off + 20], bytes[pe_off + 21]]) as usize;
    let opt_off = pe_off + 24;
    if opt_off.saturating_add(opt_size) > bytes.len() || opt_size < 0x70 {
        return Vec::new();
    }

    let magic = u16::from_le_bytes([bytes[opt_off], bytes[opt_off + 1]]);
    // DataDirectory[1] = Import Table: offset 96+8=104 (PE32 0x10b) or 112+8=120 (PE32+ 0x20b).
    let import_dir_rel = match magic {
        0x010b => 104usize,
        0x020b => 120usize,
        _ => return Vec::new(),
    };
    if opt_size < import_dir_rel + 8 {
        return Vec::new();
    }
    let import_rva = read_u32(bytes, opt_off + import_dir_rel);
    if import_rva == 0 {
        return Vec::new();
    }

    let sections_off = opt_off + opt_size;
    let mut sections = Vec::with_capacity(num_sections.min(128));
    for i in 0..num_sections.min(128) {
        let s = sections_off + i * 40;
        if s + 40 > bytes.len() {
            break;
        }
        let virt_size = read_u32(bytes, s + 8);
        let virt_addr = read_u32(bytes, s + 12);
        let raw_size = read_u32(bytes, s + 16);
        let raw_ptr = read_u32(bytes, s + 20);
        sections.push((virt_addr, virt_size.max(raw_size), raw_ptr, raw_size));
    }

    let rva_to_offset = |rva: u32| -> Option<usize> {
        for &(va, span, raw_ptr, raw_size) in &sections {
            if rva >= va && rva < va.saturating_add(span) {
                let delta = rva - va;
                if delta < raw_size {
                    let off = raw_ptr.checked_add(delta)? as usize;
                    if off < bytes.len() {
                        return Some(off);
                    }
                }
            }
        }
        None
    };

    let Some(mut desc_off) = rva_to_offset(import_rva) else {
        return Vec::new();
    };

    let mut dlls = BTreeSet::new();
    // Each IMAGE_IMPORT_DESCRIPTOR is 20 bytes; Name RVA is at offset +12.
    for _ in 0..512 {
        if desc_off + 20 > bytes.len() {
            break;
        }
        let orig_thunk = read_u32(bytes, desc_off);
        let name_rva = read_u32(bytes, desc_off + 12);
        let first_thunk = read_u32(bytes, desc_off + 16);
        if orig_thunk == 0 && name_rva == 0 && first_thunk == 0 {
            break;
        }
        if let Some(name_off) = rva_to_offset(name_rva)
            && let Some(name) = read_c_string(bytes, name_off, 256)
        {
            dlls.insert(name.to_ascii_lowercase());
        }
        desc_off += 20;
    }

    dlls.into_iter().collect()
}

/// Correlate discovered app runtime usages with installed shared runtime packages.
pub fn build_runtime_advisories(
    installed_runtimes: &[(String, String, RuntimeFamily, Option<u32>)],
    app_references: &BTreeMap<RuntimeFamily, Vec<String>>,
) -> Vec<RuntimeAdvisory> {
    installed_runtimes
        .iter()
        .map(|(app_id, name, family, shared_dll_ref_count)| {
            let refs = app_references.get(family).cloned().unwrap_or_default();
            let has_refs = !refs.is_empty() || shared_dll_ref_count.is_some_and(|c| c > 0);
            let (status, note) = if has_refs {
                (
                    RuntimeAdvisoryStatus::ReferencedByApps,
                    format!("Static reference found in {} scanned app(s).", refs.len()),
                )
            } else {
                (
                    RuntimeAdvisoryStatus::NoStaticReferenceFound,
                    RUNTIME_STATIC_DISCLAIMER.to_string(),
                )
            };
            RuntimeAdvisory {
                app_id: app_id.clone(),
                runtime_name: name.clone(),
                family: *family,
                status,
                referencing_apps: refs,
                shared_dll_ref_count: *shared_dll_ref_count,
                auto_selected: false,
                note,
            }
        })
        .collect()
}

fn read_u32(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn read_c_string(bytes: &[u8], start: usize, max_len: usize) -> Option<String> {
    let end_limit = bytes.len().min(start.saturating_add(max_len));
    let slice = &bytes[start..end_limit];
    let nul = slice.iter().position(|&b| b == 0)?;
    if nul == 0 {
        return None;
    }
    std::str::from_utf8(&slice[..nul])
        .ok()
        .map(ToString::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_pe_with_import(dll_name: &str) -> Vec<u8> {
        let mut buf = vec![0u8; 0x600];
        buf[0..2].copy_from_slice(b"MZ");
        buf[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());

        // PE header at 0x80
        let pe = 0x80;
        buf[pe..pe + 4].copy_from_slice(b"PE\0\0");
        buf[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 section
        buf[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes()); // OptionalHeader size (PE32+)

        // OptionalHeader at 0x98
        let opt = pe + 24;
        buf[opt..opt + 2].copy_from_slice(&0x020bu16.to_le_bytes()); // PE32+
        // Import table RVA = 0x2000 at opt + 120
        buf[opt + 120..opt + 124].copy_from_slice(&0x2000u32.to_le_bytes());
        buf[opt + 124..opt + 128].copy_from_slice(&40u32.to_le_bytes());

        // Section header 0 at opt + 0xF0 = 0x188: VA=0x2000, VSize=0x200, RawPtr=0x200, RawSize=0x200
        let sec = opt + 0xF0;
        buf[sec..sec + 6].copy_from_slice(b".idata");
        buf[sec + 8..sec + 12].copy_from_slice(&0x200u32.to_le_bytes());
        buf[sec + 12..sec + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        buf[sec + 16..sec + 20].copy_from_slice(&0x200u32.to_le_bytes());
        buf[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());

        // Import descriptor 0 at file offset 0x200 (RVA 0x2000): Name RVA = 0x2040
        buf[0x200 + 12..0x200 + 16].copy_from_slice(&0x2040u32.to_le_bytes());
        // Null-terminated DLL name at file offset 0x240 (RVA 0x2040)
        buf[0x240..0x240 + dll_name.len()].copy_from_slice(dll_name.as_bytes());
        buf[0x240 + dll_name.len()] = 0;
        buf
    }

    #[test]
    fn parses_pe32plus_import_table_and_classifies_runtimes() {
        let pe = synthetic_pe_with_import("VCRUNTIME140.dll");
        let dlls = parse_pe_imported_dlls(&pe);
        assert_eq!(dlls, vec!["vcruntime140.dll".to_string()]);
        assert_eq!(
            classify_imported_dll(&dlls[0]),
            Some(RuntimeFamily::VcRedist2015To2022)
        );

        let rtcfg = r#"{ "runtimeOptions": { "framework": { "name": "Microsoft.WindowsDesktop.App", "version": "8.0.0" } } }"#;
        assert_eq!(
            parse_runtimeconfig_json(rtcfg),
            vec![RuntimeFamily::DotNetModern]
        );
    }

    #[test]
    fn unreferenced_runtime_carries_disclaimer_and_stays_unselected() {
        let installed = vec![
            (
                "vc2022".to_string(),
                "Microsoft Visual C++ 2015-2022 Redistributable".to_string(),
                RuntimeFamily::VcRedist2015To2022,
                None,
            ),
            (
                "vc2013".to_string(),
                "Microsoft Visual C++ 2013 Redistributable".to_string(),
                RuntimeFamily::VcRedist2013,
                None,
            ),
        ];
        let mut refs = BTreeMap::new();
        refs.insert(
            RuntimeFamily::VcRedist2015To2022,
            vec!["Contoso Studio".to_string()],
        );
        let advisories = build_runtime_advisories(&installed, &refs);
        assert_eq!(advisories.len(), 2);
        assert_eq!(
            advisories[0].status,
            RuntimeAdvisoryStatus::ReferencedByApps
        );
        assert!(!advisories[0].auto_selected);
        assert_eq!(
            advisories[1].status,
            RuntimeAdvisoryStatus::NoStaticReferenceFound
        );
        assert!(!advisories[1].auto_selected);
        assert!(advisories[1].note.contains("No static reference found"));
    }

    #[test]
    fn classifies_common_runtime_display_names_and_skips_development_kits() {
        for (name, expected) in [
            (
                "Microsoft Visual C++ 2015-2022 Redistributable (x64) - 14.44.35211",
                Some(RuntimeFamily::VcRedist2015To2022),
            ),
            (
                "Microsoft Visual C++ 2013 Redistributable (x86) - 12.0.40664",
                Some(RuntimeFamily::VcRedist2013),
            ),
            (
                "Microsoft .NET Framework 4.8.1",
                Some(RuntimeFamily::DotNetFramework),
            ),
            (
                "Microsoft .NET Runtime - 8.0.11 (x64)",
                Some(RuntimeFamily::DotNetModern),
            ),
            (
                "Microsoft ASP.NET Core 8.0.11 Shared Framework (x64)",
                Some(RuntimeFamily::DotNetModern),
            ),
            (
                "Java 8 Update 411 (64-bit)",
                Some(RuntimeFamily::JavaRuntime),
            ),
            (
                "Java(TM) SE Runtime Environment 8",
                Some(RuntimeFamily::JavaRuntime),
            ),
            ("Java(TM) SE Development Kit 8 Update 411 (64-bit)", None),
            ("Contoso Editor", None),
        ] {
            assert_eq!(classify_installed_runtime_name(name), expected, "{name}");
        }
    }
}
