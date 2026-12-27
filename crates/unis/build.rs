use std::path::PathBuf;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let repo_root = manifest_dir
        .ancestors()
        .nth(2)
        .expect("workspace root")
        .to_path_buf();
    let icon_path = repo_root.join("assets").join("unis.ico");

    println!("cargo:rerun-if-changed={}", icon_path.display());
    println!("cargo:rerun-if-env-changed=UNIS_VERSION");

    let version = std::env::var("UNIS_VERSION")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let numeric = numeric_version(&version);

    let quote = |path: &std::path::Path| {
        path.to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    };
    // Note: GPUI embeds RT_MANIFEST resource #1 (PerMonitorV2 DPI awareness,
    // longPathAware, Common Controls v6, Windows 10/11 compatibility), so this
    // resource script only embeds resource #1 ICON and VS_VERSION_INFO.
    let rc_content = format!(
        "#pragma code_page(65001)\n\
#include <winver.h>\n\
1 ICON \"{}\"\n\
VS_VERSION_INFO VERSIONINFO\n\
FILEVERSION {numeric}\n\
PRODUCTVERSION {numeric}\n\
FILEOS VOS_NT_WINDOWS32\n\
FILETYPE VFT_APP\n\
BEGIN\n\
  BLOCK \"StringFileInfo\"\n\
  BEGIN\n\
    BLOCK \"040904B0\"\n\
    BEGIN\n\
      VALUE \"CompanyName\", \"unis contributors\\0\"\n\
      VALUE \"FileDescription\", \"unis - Windows Uninstall Utility\\0\"\n\
      VALUE \"FileVersion\", \"{version}\\0\"\n\
      VALUE \"InternalName\", \"unis\\0\"\n\
      VALUE \"LegalCopyright\", \"Copyright (C) unis contributors (AGPL-3.0-only)\\0\"\n\
      VALUE \"OriginalFilename\", \"unis.exe\\0\"\n\
      VALUE \"ProductName\", \"unis\\0\"\n\
      VALUE \"ProductVersion\", \"{version}\\0\"\n\
    END\n\
  END\n\
  BLOCK \"VarFileInfo\"\n\
  BEGIN\n\
    VALUE \"Translation\", 0x0409, 1200\n\
  END\n\
END\n",
        quote(&icon_path),
    );

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let rc_file = out_dir.join("unis.rc");
    std::fs::write(&rc_file, rc_content).expect("write generated unis.rc");
    embed_resource::compile_for(&rc_file, ["unis"], embed_resource::NONE)
        .manifest_required()
        .expect("compile unis Windows resources");
}

fn numeric_version(version: &str) -> String {
    let core = version.split(['-', '+']).next().unwrap_or("0.0.0");
    let mut parts = core.split('.').map(|part| part.parse::<u16>().unwrap_or(0));
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    format!("{major},{minor},{patch},0")
}
