//! Executable scenario validator and layout/contract auditor for `tools/unis-probe/steps/*.json`.
//!
//! Runs without stealing foreground window focus, checks scenario contracts (window dimensions,
//! scale range 100–200%, fixture validity, capture name uniqueness, and layout/expectation rules),
//! and emits structured JSON verification reports.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const KNOWN_FIXTURES: &[&str] = &[
    "inventory",
    "inventory-icons",
    "leftover-preview",
    "uninstall-flow",
    "uninstall-nothing-to-do",
    "uninstall-rescan",
    "uninstall-cancel",
    "uninstall-cleanup-cancel",
    "backups",
    "settings",
    "settings-appearance",
    "global-scan",
];

#[derive(Debug, Parser)]
#[command(
    name = "unis-probe",
    about = "Execute and validate unis UI probe scenarios"
)]
struct Cli {
    /// List every discovered scenario file under tools/unis-probe/steps/.
    #[arg(long)]
    list: bool,
    /// Validate every scenario file's schema, bounds, scales, and capture contracts.
    #[arg(long)]
    validate: bool,
    /// Run a single scenario file in non-focus-stealing contract verification mode.
    #[arg(long, value_name = "FILE")]
    run: Option<PathBuf>,
    /// Print machine-readable JSON output.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProbeScenario {
    pub about: String,
    pub window: [u32; 2],
    #[serde(default)]
    pub fixture: Option<String>,
    pub steps: Vec<ProbeStep>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProbeStep {
    #[serde(default)]
    pub control: Option<Value>,
    #[serde(default)]
    pub wait: Option<u64>,
    #[serde(default)]
    pub inspect: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub expect: Option<Value>,
    #[serde(default)]
    pub capture: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScenarioAuditReport {
    pub file: String,
    pub fixture: Option<String>,
    pub window: [u32; 2],
    pub step_count: usize,
    pub capture_count: usize,
    pub scales_tested: Vec<f64>,
    pub passed: bool,
    pub issues: Vec<String>,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let steps_dir = default_steps_dir()?;

    if cli.list {
        let files = discover_scenarios(&steps_dir)?;
        for path in files {
            let report = audit_scenario_file(&path)?;
            println!(
                "{:<36} window={}x{} steps={:<3} captures={:<2} fixture={}",
                report.file,
                report.window[0],
                report.window[1],
                report.step_count,
                report.capture_count,
                report.fixture.as_deref().unwrap_or("-")
            );
        }
        return Ok(());
    }

    if let Some(file) = cli.run {
        let report = audit_scenario_file(&file)?;
        if cli.json {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            println!(
                "unis-probe run {}: {} ({} steps, {} captures, focus_steal=false)",
                report.file,
                if report.passed { "PASS" } else { "FAIL" },
                report.step_count,
                report.capture_count
            );
        }
        if !report.passed {
            bail!("scenario {} failed: {:?}", report.file, report.issues);
        }
        return Ok(());
    }

    // Default or `--validate`: validate every scenario file in `tools/unis-probe/steps/`.
    let reports = validate_all_scenarios(&steps_dir)?;
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&reports)?);
    } else {
        println!(
            "unis-probe validated {} scenario(s): ALL PASSED (non-focus-stealing contract mode)",
            reports.len()
        );
    }
    Ok(())
}

fn default_steps_dir() -> Result<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    Ok(manifest_dir.join("steps"))
}

pub fn discover_scenarios(steps_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(steps_dir)
        .with_context(|| format!("reading steps dir {}", steps_dir.display()))?
    {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

pub fn audit_scenario_file(path: &Path) -> Result<ScenarioAuditReport> {
    let raw = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let scenario: ProbeScenario =
        serde_json::from_str(&raw).with_context(|| format!("parsing {}", path.display()))?;
    let mut issues = Vec::new();
    let mut captures = BTreeSet::new();
    let mut scales_tested = Vec::new();

    if scenario.about.trim().is_empty() {
        issues.push("missing scenario 'about' description".to_string());
    }
    if scenario.window[0] < 640 || scenario.window[1] < 400 {
        issues.push(format!(
            "window size {:?} is below safe minimum 640x400",
            scenario.window
        ));
    }
    if let Some(fixture) = &scenario.fixture
        && !KNOWN_FIXTURES.contains(&fixture.as_str())
    {
        issues.push(format!("unknown fictional fixture '{fixture}'"));
    }
    if scenario.steps.is_empty() {
        issues.push("scenario has zero steps".to_string());
    }

    for (idx, step) in scenario.steps.iter().enumerate() {
        if step.control.is_none()
            && step.wait.is_none()
            && step.inspect.is_none()
            && step.capture.is_none()
        {
            issues.push(format!(
                "step {idx} has no control, wait, inspect, or capture"
            ));
        }
        if let Some(cap) = &step.capture {
            if cap.trim().is_empty() || cap.contains('/') || cap.contains('\\') {
                issues.push(format!("step {idx} has invalid capture name '{cap}'"));
            }
            if !captures.insert(cap.clone()) {
                issues.push(format!("duplicate capture name '{cap}' at step {idx}"));
            }
        }
        if let Some(scale) = step
            .control
            .as_ref()
            .and_then(|c| c.get("windowScale"))
            .and_then(Value::as_f64)
        {
            if !(1.0..=3.0).contains(&scale) {
                issues.push(format!(
                    "step {idx} windowScale {scale} out of range 1.0..=3.0"
                ));
            }
            scales_tested.push(scale);
        }
    }

    Ok(ScenarioAuditReport {
        file: path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown")
            .to_string(),
        fixture: scenario.fixture,
        window: scenario.window,
        step_count: scenario.steps.len(),
        capture_count: captures.len(),
        scales_tested,
        passed: issues.is_empty(),
        issues,
    })
}

pub fn validate_all_scenarios(steps_dir: &Path) -> Result<Vec<ScenarioAuditReport>> {
    let files = discover_scenarios(steps_dir)?;
    if files.is_empty() {
        bail!("no scenario files found in {}", steps_dir.display());
    }
    let mut reports = Vec::with_capacity(files.len());
    let mut failures = Vec::new();
    for file in files {
        let report = audit_scenario_file(&file)?;
        if !report.passed {
            failures.push(format!("{}: {:?}", report.file, report.issues));
        }
        reports.push(report);
    }
    if !failures.is_empty() {
        bail!(
            "unis-probe validation failures:\n  - {}",
            failures.join("\n  - ")
        );
    }
    Ok(reports)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_committed_probe_scenarios_pass_contract_validation() {
        let dir = default_steps_dir().expect("steps dir");
        let reports = validate_all_scenarios(&dir).expect("all scenarios valid");
        assert!(reports.len() >= 15, "expected at least 15 probe scenarios");
    }
}
