//! Unified workspace automation and policy-as-tests (`cargo xtask`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde::Deserialize;

#[derive(Debug, Parser)]
#[command(
    name = "xtask",
    about = "Workspace quality and release automation for unis"
)]
struct Cli {
    #[command(subcommand)]
    command: Task,
}

#[derive(Debug, Subcommand)]
enum Task {
    /// Run full local verification: policy, i18n, cycles, unis-probe validation, fmt, clippy, test.
    Check,
    /// Route minimal sufficient validation based on changed file paths.
    Verify {
        /// Changed repository-relative file paths.
        #[arg(long = "changed", value_name = "PATH")]
        changed: Vec<String>,
    },
    /// Enforce source policy rules (no mod.rs, crate layer boundaries, theme tokens, no hardcoded CJK UI copy).
    Policy,
    /// Verify key and `{placeholder}` parity across every catalog in `locales/`.
    I18n,
    /// Verify the workspace crate dependency graph has no cycles.
    Cycles,
    /// Assemble `changes/*.md` records into bilingual English + Chinese release changelog sections.
    Changelog {
        /// Optional release version heading (e.g. `0.2.0`).
        #[arg(long)]
        version: Option<String>,
    },
    /// Enforce release binary and installer size budgets from `.github/perf/size-budget.json`.
    SizeBudget {
        #[arg(long)]
        exe: Option<PathBuf>,
        #[arg(long)]
        shim: Option<PathBuf>,
        #[arg(long)]
        installer: Option<PathBuf>,
    },
}

#[derive(Debug, Deserialize)]
struct SizeBudgetConfig {
    max_exe_bytes: u64,
    max_shim_bytes: u64,
    max_installer_bytes: u64,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = workspace_root()?;
    match cli.command {
        Task::Check => {
            run_policy_checks(&root)?;
            run_i18n_checks(&root)?;
            run_cycle_checks(&root)?;
            run_cargo(&root, &["fmt", "--all", "--check"])?;
            run_cargo(
                &root,
                &["run", "--locked", "-p", "unis-probe", "--", "--validate"],
            )?;
            run_cargo(
                &root,
                &[
                    "clippy",
                    "--locked",
                    "--workspace",
                    "--all-targets",
                    "--",
                    "-D",
                    "warnings",
                ],
            )?;
            run_cargo(&root, &["test", "--locked", "--workspace"])?;
            println!("xtask check: ALL PASSED");
        }
        Task::Verify { changed } => run_scoped_verify(&root, &changed)?,
        Task::Policy => {
            run_policy_checks(&root)?;
            println!("xtask policy: OK");
        }
        Task::I18n => {
            run_i18n_checks(&root)?;
            println!("xtask i18n: OK");
        }
        Task::Cycles => {
            run_cycle_checks(&root)?;
            println!("xtask cycles: OK");
        }
        Task::Changelog { version } => {
            let output = assemble_changelog(&root, version.as_deref())?;
            print!("{output}");
        }
        Task::SizeBudget {
            exe,
            shim,
            installer,
        } => {
            check_size_budgets(&root, exe.as_deref(), shim.as_deref(), installer.as_deref())?;
            println!("xtask size-budget: OK");
        }
    }
    Ok(())
}

fn workspace_root() -> Result<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .context("unable to resolve workspace root from tools/xtask")
}

fn run_cargo(root: &Path, args: &[&str]) -> Result<()> {
    let status = Command::new("cargo")
        .args(args)
        .current_dir(root)
        .status()
        .with_context(|| format!("failed to launch cargo {}", args.join(" ")))?;
    if !status.success() {
        bail!("cargo {} exited with {status}", args.join(" "));
    }
    Ok(())
}

fn run_scoped_verify(root: &Path, changed: &[String]) -> Result<()> {
    if changed.is_empty() {
        run_policy_checks(root)?;
        run_i18n_checks(root)?;
        run_cycle_checks(root)?;
        println!("xtask verify (default fast policy checks): OK");
        return Ok(());
    }
    let docs_only = changed.iter().all(|p| {
        let norm = p.replace('\\', "/");
        norm.starts_with("docs/") || norm.ends_with(".md") || norm.starts_with("changes/")
    });
    if docs_only {
        println!("xtask verify: docs-only changes detected; skipping Rust build.");
        return Ok(());
    }
    run_policy_checks(root)?;
    run_i18n_checks(root)?;
    run_cycle_checks(root)?;

    let mut crates = BTreeSet::new();
    for path in changed {
        let norm = path.replace('\\', "/");
        if norm.starts_with("crates/core/") {
            crates.insert("unis-core");
        } else if norm.starts_with("crates/platform/") {
            crates.insert("unis-platform");
        } else if norm.starts_with("crates/app/") {
            crates.insert("unis-app");
        } else if norm.starts_with("crates/ui/") || norm.starts_with("locales/") {
            crates.insert("unis-ui");
        } else if norm.starts_with("crates/cli/") {
            crates.insert("unis-cli");
        } else if norm.starts_with("crates/shim/") {
            crates.insert("unis-shim");
        } else {
            crates.clear();
            break;
        }
    }

    run_cargo(root, &["fmt", "--all", "--check"])?;
    if crates.is_empty() {
        run_cargo(
            root,
            &[
                "clippy",
                "--locked",
                "--workspace",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        )?;
        run_cargo(root, &["test", "--locked", "--workspace"])?;
    } else {
        for pkg in &crates {
            run_cargo(
                root,
                &[
                    "clippy",
                    "--locked",
                    "-p",
                    pkg,
                    "--all-targets",
                    "--",
                    "-D",
                    "warnings",
                ],
            )?;
            run_cargo(root, &["test", "--locked", "-p", pkg])?;
        }
    }
    Ok(())
}

/// Automated source-policy enforcement (policy-as-tests).
pub fn run_policy_checks(root: &Path) -> Result<()> {
    let mut violations = Vec::new();

    // 1. No `mod.rs` anywhere in `crates/` or `tools/`.
    for dir in ["crates", "tools"] {
        let base = root.join(dir);
        if base.is_dir() {
            visit_files(&base, &mut |path| {
                if path.file_name().and_then(|n| n.to_str()) == Some("mod.rs") {
                    violations.push(format!("forbidden mod.rs file: {}", rel(root, path)));
                }
            })?;
        }
    }

    // 2. Crate layer dependency boundaries.
    let layer_rules: &[(&str, &[&str])] = &[
        (
            "crates/core/Cargo.toml",
            &[
                "windows",
                "gpui",
                "gpui-kit",
                "unis-platform",
                "unis-app",
                "unis-ui",
                "unis-cli",
            ],
        ),
        (
            "crates/platform/Cargo.toml",
            &["gpui", "gpui-kit", "unis-app", "unis-ui", "unis-cli"],
        ),
        (
            "crates/app/Cargo.toml",
            &["gpui", "gpui-kit", "unis-ui", "unis-cli"],
        ),
        ("crates/ui/Cargo.toml", &["unis-platform", "windows"]),
    ];
    for (manifest_rel, forbidden) in layer_rules {
        let content = fs::read_to_string(root.join(manifest_rel))
            .with_context(|| format!("reading {manifest_rel}"))?;
        let deps = parse_direct_deps(&content);
        for bad in *forbidden {
            if deps.contains(*bad) {
                violations.push(format!(
                    "layer boundary violation in {manifest_rel}: forbidden dependency '{bad}'"
                ));
            }
        }
    }

    // 3. No `todo!`, `dbg!`, or `unimplemented!` in production source code;
    //    no literal `#RRGGBB` hex colors or hardcoded CJK UI copy in production UI view code.
    visit_files(&root.join("crates"), &mut |path| {
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            return;
        }
        let rel_path = rel(root, path);
        let is_test_file =
            rel_path.ends_with("tests.rs") || rel_path.ends_with("headless_tests.rs");
        let Ok(content) = fs::read_to_string(path) else {
            return;
        };
        let prod_lines = production_lines(&content, is_test_file);

        for (lineno, line) in &prod_lines {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            for macro_name in ["todo!(", "dbg!(", "unimplemented!("] {
                if trimmed.contains(macro_name) {
                    violations.push(format!(
                        "forbidden `{macro_name}` in production code: {rel_path}:{lineno}"
                    ));
                }
            }
        }

        // UI view rules (excluding theme.rs, i18n.rs, and test files).
        if rel_path.starts_with("crates/ui/src/")
            && !is_test_file
            && rel_path != "crates/ui/src/theme.rs"
            && rel_path != "crates/ui/src/i18n.rs"
        {
            for (lineno, line) in &prod_lines {
                let code = strip_line_comment(line);
                if has_literal_hex_color(code) {
                    violations.push(format!(
                        "literal hex color in UI view (use semantic theme tokens): {rel_path}:{lineno}"
                    ));
                }
                if has_cjk_in_string_literal(code) {
                    violations.push(format!(
                        "hardcoded CJK UI string outside locales/: {rel_path}:{lineno}"
                    ));
                }
            }
        }
    })?;

    if !violations.is_empty() {
        bail!(
            "source policy checks failed ({} violation(s)):\n  - {}",
            violations.len(),
            violations.join("\n  - ")
        );
    }
    Ok(())
}

/// Verify exact key set and `{placeholder}` set parity across every `locales/*.json` catalog.
pub fn run_i18n_checks(root: &Path) -> Result<()> {
    let locales_dir = root.join("locales");
    let mut catalogs: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for entry in fs::read_dir(&locales_dir).context("reading locales/")? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown")
            .to_string();
        let raw = fs::read_to_string(&path).with_context(|| format!("reading {name}"))?;
        let val: serde_json::Value =
            serde_json::from_str(&raw).with_context(|| format!("invalid JSON in {name}"))?;
        let obj = val
            .as_object()
            .with_context(|| format!("{name} must be a JSON object"))?;
        let mut map = BTreeMap::new();
        for (k, v) in obj {
            let s = v
                .as_str()
                .with_context(|| format!("{name}:{k} must be a string"))?;
            if s.trim().is_empty() {
                bail!("empty translation value for {name}:{k}");
            }
            map.insert(k.clone(), s.to_string());
        }
        catalogs.insert(name, map);
    }

    let reference = catalogs
        .get("en.json")
        .context("locales/en.json is missing")?;
    let ref_keys: BTreeSet<&String> = reference.keys().collect();

    for (name, map) in &catalogs {
        let keys: BTreeSet<&String> = map.keys().collect();
        if keys != ref_keys {
            let missing: Vec<_> = ref_keys.difference(&keys).collect();
            let extra: Vec<_> = keys.difference(&ref_keys).collect();
            bail!("{name} key parity failed: missing={missing:?}, extra={extra:?}");
        }
        for (k, v) in map {
            let expected_ph = extract_placeholders(&reference[k]);
            let actual_ph = extract_placeholders(v);
            if actual_ph != expected_ph {
                bail!(
                    "{name}:{k} placeholder mismatch: expected {expected_ph:?}, got {actual_ph:?}"
                );
            }
        }
    }
    Ok(())
}

/// Verify the internal workspace crate dependency graph is strictly acyclic.
pub fn run_cycle_checks(root: &Path) -> Result<()> {
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for dir in ["crates", "tools"] {
        let base = root.join(dir);
        if !base.is_dir() {
            continue;
        }
        for entry in fs::read_dir(&base)? {
            let manifest = entry?.path().join("Cargo.toml");
            if !manifest.is_file() {
                continue;
            }
            let content = fs::read_to_string(&manifest)?;
            if let Some(pkg) = parse_package_name(&content) {
                let deps = parse_direct_deps(&content)
                    .into_iter()
                    .filter(|d| d.starts_with("unis") || d == "xtask")
                    .collect();
                graph.insert(pkg, deps);
            }
        }
    }

    let mut visited = BTreeSet::new();
    let mut visiting = BTreeSet::new();
    for node in graph.keys() {
        if has_cycle(node, &graph, &mut visited, &mut visiting) {
            bail!("workspace crate dependency cycle detected involving '{node}'");
        }
    }
    Ok(())
}

fn has_cycle(
    node: &str,
    graph: &BTreeMap<String, BTreeSet<String>>,
    visited: &mut BTreeSet<String>,
    visiting: &mut BTreeSet<String>,
) -> bool {
    if visited.contains(node) {
        return false;
    }
    if !visiting.insert(node.to_string()) {
        return true;
    }
    if let Some(neighbors) = graph.get(node) {
        for next in neighbors {
            if has_cycle(next, graph, visited, visiting) {
                return true;
            }
        }
    }
    visiting.remove(node);
    visited.insert(node.to_string());
    false
}

/// Assemble `changes/*.md` frontmatter into bilingual English + Chinese release changelog sections.
pub fn assemble_changelog(root: &Path, version: Option<&str>) -> Result<String> {
    let changes_dir = root.join("changes");
    let mut entries = Vec::new();
    if changes_dir.is_dir() {
        for entry in fs::read_dir(&changes_dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md")
                || path.file_name().and_then(|n| n.to_str()) == Some("README.md")
            {
                continue;
            }
            let raw = fs::read_to_string(&path)?;
            let mut summary_en = String::new();
            let mut summary_zh = String::new();
            let mut kind = String::from("chore");
            for line in raw.lines().take(20) {
                if let Some(v) = line.strip_prefix("type:") {
                    kind = v.trim().to_string();
                } else if let Some(v) = line.strip_prefix("summary_en:") {
                    summary_en = v.trim().to_string();
                } else if let Some(v) = line.strip_prefix("summary_zh:") {
                    summary_zh = v.trim().to_string();
                }
            }
            if !summary_en.is_empty() {
                entries.push((
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string(),
                    kind,
                    summary_en,
                    summary_zh,
                ));
            }
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let heading = version.unwrap_or("Unreleased");
    let mut out = format!("## {heading}\n\n### English\n");
    for (_, kind, en, _) in &entries {
        out.push_str(&format!("- **{kind}**: {en}\n"));
    }
    out.push_str("\n### 中文\n");
    for (_, kind, en, zh) in &entries {
        let text = if zh.is_empty() { en } else { zh };
        out.push_str(&format!("- **{kind}**: {text}\n"));
    }
    Ok(out)
}

fn check_size_budgets(
    root: &Path,
    exe: Option<&Path>,
    shim: Option<&Path>,
    installer: Option<&Path>,
) -> Result<()> {
    let raw = fs::read_to_string(root.join(".github/perf/size-budget.json"))
        .context("reading .github/perf/size-budget.json")?;
    let budget: SizeBudgetConfig = serde_json::from_str(&raw)?;
    let checks = [
        ("unis.exe", exe, budget.max_exe_bytes),
        ("unis.com", shim, budget.max_shim_bytes),
        ("installer", installer, budget.max_installer_bytes),
    ];
    for (label, path_opt, limit) in checks {
        if let Some(path) = path_opt {
            let len = fs::metadata(path)
                .with_context(|| format!("reading size of {}", path.display()))?
                .len();
            if len > limit {
                bail!(
                    "{label} size {len} bytes exceeds budget of {limit} bytes ({})",
                    path.display()
                );
            }
            println!("{label}: {len} / {limit} bytes (OK)");
        }
    }
    Ok(())
}

fn visit_files(dir: &Path, f: &mut dyn FnMut(&Path)) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some("target") {
                continue;
            }
            visit_files(&path, f)?;
        } else if path.is_file() {
            f(&path);
        }
    }
    Ok(())
}

fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn parse_package_name(toml: &str) -> Option<String> {
    let mut in_pkg = false;
    for line in toml.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_pkg = t == "[package]";
            continue;
        }
        if in_pkg && let Some(rest) = t.strip_prefix("name") {
            let val = rest.trim().strip_prefix('=')?.trim().trim_matches('"');
            return Some(val.to_string());
        }
    }
    None
}

fn parse_direct_deps(toml: &str) -> BTreeSet<String> {
    let mut deps = BTreeSet::new();
    let mut in_deps = false;
    for line in toml.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_deps = t == "[dependencies]"
                || t.ends_with(".dependencies]")
                || t == "[build-dependencies]";
            if t.contains("dev-dependencies") {
                in_deps = false;
            }
            continue;
        }
        if in_deps
            && !t.is_empty()
            && !t.starts_with('#')
            && let Some((name, _)) = t.split_once('=')
        {
            let dep = name.trim().split('.').next().unwrap_or("").trim();
            if !dep.is_empty() {
                deps.insert(dep.to_string());
            }
        }
    }
    deps
}

fn production_lines(content: &str, is_test_file: bool) -> Vec<(usize, &str)> {
    if is_test_file {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        // Stop scanning once the inline `#[cfg(test)]` module starts at the end of a file.
        if line.trim() == "#[cfg(test)]" {
            break;
        }
        out.push((idx + 1, line));
    }
    out
}

fn strip_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_str = false;
    let mut escaped = false;
    let mut i = 0;
    while i < bytes.len() {
        if in_str {
            if escaped {
                escaped = false;
            } else if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'"' {
                in_str = false;
            }
        } else if bytes[i] == b'"' {
            in_str = true;
        } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            return &line[..i];
        }
        i += 1;
    }
    line
}

fn has_literal_hex_color(code: &str) -> bool {
    let bytes = code.as_bytes();
    let mut in_str = false;
    let mut escaped = false;
    let mut i = 0;
    while i < bytes.len() {
        if in_str {
            if escaped {
                escaped = false;
            } else if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'"' {
                in_str = false;
            } else if bytes[i] == b'#'
                && i + 7 <= bytes.len()
                && bytes[i + 1..i + 7].iter().all(|b| b.is_ascii_hexdigit())
            {
                return true;
            }
        } else if bytes[i] == b'"' {
            in_str = true;
        }
        i += 1;
    }
    false
}

fn has_cjk_in_string_literal(code: &str) -> bool {
    let mut in_str = false;
    let mut escaped = false;
    for ch in code.chars() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            } else if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
                return true;
            }
        } else if ch == '"' {
            in_str = true;
        }
    }
    false
}

fn extract_placeholders(text: &str) -> BTreeSet<String> {
    let mut placeholders = BTreeSet::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{'
            && let Some(end) = text[i + 1..].find('}')
        {
            let inner = &text[i + 1..i + 1 + end];
            if !inner.is_empty()
                && inner
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                placeholders.insert(inner.to_string());
            }
            i = i + 2 + end;
            continue;
        }
        i += 1;
    }
    placeholders
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_passes_policy_i18n_and_cycle_checks() {
        let root = workspace_root().expect("workspace root");
        run_policy_checks(&root).expect("policy checks must pass");
        run_i18n_checks(&root).expect("i18n checks must pass");
        run_cycle_checks(&root).expect("cycle checks must pass");
    }

    #[test]
    fn changelog_assembly_renders_bilingual_sections() {
        let root = workspace_root().expect("workspace root");
        let md = assemble_changelog(&root, Some("0.2.0")).expect("assemble changelog");
        assert!(md.contains("## 0.2.0"));
        assert!(md.contains("### English"));
        assert!(md.contains("### 中文"));
    }
}
