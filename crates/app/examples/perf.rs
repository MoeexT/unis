//! Synthetic performance harness for unis.
//!
//! Run with:
//!   cargo run --release --locked -p unis-app --example perf -- \
//!     --unis-exe target/release/unis.exe --output target/perf-report.json

use std::env;
use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use serde::Serialize;
use tempfile::tempdir;
use unis_app::{LeftoverPreviewSession, installed_apps_from_entries, leftover_snapshot_plan_with};
use unis_core::{
    AppFilter, AppSortKey, AppSource, InstallScope, InstalledApp, LeftoverTarget, RegistryHive,
    RegistryView, SortDirection, SortSpec, SystemLocations, evaluate_leftover_plan,
    query_app_indices,
};
use unis_platform::{
    BackupRequest, BackupRunOutcome, BackupStore, SnapshotSource, UninstallEntry,
    WindowsBackupStore, WindowsSnapshotSource,
};

const INVENTORY_ENTRIES: usize = 5_000;
const LEFTOVER_DIRECTORIES: usize = 100;
const LEFTOVER_FILES_PER_DIRECTORY: usize = 100;
const BACKUP_FILES: usize = 200;

#[derive(Debug, Serialize)]
struct PerfReport {
    schema: u32,
    profile: &'static str,
    fixtures: Fixtures,
    metrics: Metrics,
}

#[derive(Debug, Serialize)]
struct Fixtures {
    installed_entries: usize,
    leftover_files: usize,
    backup_files: usize,
}

#[derive(Debug, Serialize)]
struct Metrics {
    cli_cold_start_ms: f64,
    cli_warm_start_ms: f64,
    inventory_5000_load_ms: f64,
    inventory_5000_query_ms: f64,
    leftover_scan_10000_files_ms: f64,
    backup_200_files_ms: f64,
    restore_200_files_ms: f64,
}

struct Options {
    unis_exe: PathBuf,
    output: Option<PathBuf>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("perf error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let options = parse_options()?;
    let root = tempdir().map_err(|error| format!("creating temp dir failed: {error}"))?;

    let entries = synthetic_entries();
    let (cold_start_ms, warm_start_ms) = measure_cli_start(&options.unis_exe)?;
    let (inventory_load_ms, inventory_query_ms) = measure_inventory(&entries)?;
    let leftover_scan_ms = measure_leftover_scan(root.path())?;
    let (backup_ms, restore_ms) = measure_backup_restore(root.path())?;

    let report = PerfReport {
        schema: 1,
        profile: "synthetic-release",
        fixtures: Fixtures {
            installed_entries: INVENTORY_ENTRIES,
            leftover_files: LEFTOVER_DIRECTORIES * LEFTOVER_FILES_PER_DIRECTORY,
            backup_files: BACKUP_FILES,
        },
        metrics: Metrics {
            cli_cold_start_ms: round_ms(cold_start_ms),
            cli_warm_start_ms: round_ms(warm_start_ms),
            inventory_5000_load_ms: round_ms(inventory_load_ms),
            inventory_5000_query_ms: round_ms(inventory_query_ms),
            leftover_scan_10000_files_ms: round_ms(leftover_scan_ms),
            backup_200_files_ms: round_ms(backup_ms),
            restore_200_files_ms: round_ms(restore_ms),
        },
    };
    let json = serde_json::to_string_pretty(&report)
        .map_err(|error| format!("serializing report failed: {error}"))?;
    if let Some(output) = &options.output {
        if let Some(parent) = output
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)
                .map_err(|error| format!("creating {} failed: {error}", parent.display()))?;
        }
        fs::write(output, format!("{json}\n"))
            .map_err(|error| format!("writing {} failed: {error}", output.display()))?;
    }
    println!("{json}");
    Ok(())
}

fn parse_options() -> Result<Options, String> {
    let mut unis_exe =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/release/unis.exe");
    let mut output = None;
    let mut args = env::args().skip(1);
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--unis-exe" => {
                unis_exe = PathBuf::from(
                    args.next()
                        .ok_or_else(|| "--unis-exe requires a path".to_string())?,
                );
            }
            "--output" => {
                output = Some(PathBuf::from(
                    args.next()
                        .ok_or_else(|| "--output requires a path".to_string())?,
                ));
            }
            "-h" | "--help" => {
                println!("usage: perf [--unis-exe <path>] [--output <path>]");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Options { unis_exe, output })
}

fn round_ms(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn median_ms<F>(iterations: usize, mut run: F) -> Result<f64, String>
where
    F: FnMut() -> Result<(), String>,
{
    let mut samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let start = Instant::now();
        run()?;
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    Ok(samples[samples.len() / 2])
}

fn measure_cli_start(exe: &Path) -> Result<(f64, f64), String> {
    if !exe.is_file() {
        return Err(format!(
            "unis executable not found at {}; build `cargo build --release --locked -p unis --bin unis` first",
            exe.display()
        ));
    }
    let mut samples = Vec::with_capacity(5);
    for _ in 0..5 {
        let start = Instant::now();
        let status = Command::new(exe)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| format!("launching {} failed: {error}", exe.display()))?;
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if !status.success() {
            return Err(format!("{} --version exited with {status}", exe.display()));
        }
        samples.push(elapsed);
    }
    let cold = samples[0];
    let mut warm = samples[1..].to_vec();
    warm.sort_by(f64::total_cmp);
    Ok((cold, warm[warm.len() / 2]))
}

fn synthetic_entries() -> Vec<UninstallEntry> {
    (0..INVENTORY_ENTRIES)
        .map(|index| UninstallEntry {
            hive: if index % 3 == 0 {
                RegistryHive::CurrentUser
            } else {
                RegistryHive::LocalMachine
            },
            view: if index % 2 == 0 {
                RegistryView::Registry64
            } else {
                RegistryView::Registry32
            },
            key: format!("Contoso App {index:04}_is1"),
            display_name: format!("Contoso App {index:04}"),
            display_version: Some(format!("{}.{}.{}", index % 7 + 1, index % 13, index % 29)),
            publisher: Some(format!("Contoso Publisher {}", index % 19)),
            install_location: Some(format!(r"C:\Program Files\Contoso\App{index:04}")),
            display_icon: None,
            uninstall_string: Some(format!(
                r#""C:\Program Files\Contoso\App{index:04}\uninstall.exe""#
            )),
            quiet_uninstall_string: Some(format!(
                r#""C:\Program Files\Contoso\App{index:04}\uninstall.exe" /S"#
            )),
            estimated_size_kb: Some((index * 137 % 500_000) as u32),
            install_date: Some(format!("2026{:02}{:02}", index % 12 + 1, index % 28 + 1)),
            release_type: None,
            parent_key_name: None,
            system_component: false,
            windows_installer: false,
        })
        .collect()
}

fn measure_inventory(entries: &[UninstallEntry]) -> Result<(f64, f64), String> {
    let apps = installed_apps_from_entries(entries.to_vec());
    if apps.len() != INVENTORY_ENTRIES {
        return Err(format!(
            "inventory fixture produced {} apps instead of {INVENTORY_ENTRIES}",
            apps.len()
        ));
    }

    let load_ms = median_ms(5, || {
        let apps = installed_apps_from_entries(entries.to_vec());
        black_box(apps.len());
        Ok(())
    })?;

    let filter = AppFilter::default();
    let sort = SortSpec::new(AppSortKey::Name, SortDirection::Ascending);
    let query_ms = median_ms(10, || {
        let indices = query_app_indices(&apps, &filter, sort);
        black_box(indices.len());
        Ok(())
    })?;
    Ok((load_ms, query_ms))
}

fn synthetic_locations(root: &Path) -> SystemLocations {
    let path = |name: &str| Some(root.join(name));
    SystemLocations {
        windows_dir: path("windows"),
        program_files: path("program_files"),
        program_files_x86: path("program_files_x86"),
        program_data: path("program_data"),
        local_app_data: path("local_app_data"),
        roaming_app_data: path("roaming_app_data"),
        user_profile: path("user_profile"),
        documents: path("documents"),
        desktop: path("desktop"),
        downloads: path("downloads"),
        public_desktop: path("public_desktop"),
        start_menu: path("start_menu"),
        common_start_menu: path("common_start_menu"),
    }
}

fn synthetic_app(id: &str, name: &str, install_location: PathBuf) -> InstalledApp {
    InstalledApp {
        id: id.to_string(),
        name: name.to_string(),
        version: Some("1.0.0".to_string()),
        publisher: Some("Contoso".to_string()),
        install_location: Some(install_location),
        display_icon: None,
        uninstall_string: None,
        quiet_uninstall_string: None,
        estimated_size_kb: None,
        install_date: None,
        source: AppSource::Registry {
            hive: RegistryHive::CurrentUser,
            view: RegistryView::Registry64,
            key: "Contoso Perf".to_string(),
        },
        install_scope: InstallScope::CurrentUser,
        system_component: false,
        is_update: false,
    }
}

fn measure_leftover_scan(root: &Path) -> Result<f64, String> {
    let locations = synthetic_locations(root);
    let app_directory = root.join("program_files").join("Contoso Scan");
    for directory in 0..LEFTOVER_DIRECTORIES {
        let path = app_directory.join(format!("group-{directory:03}"));
        fs::create_dir_all(&path)
            .map_err(|error| format!("creating {} failed: {error}", path.display()))?;
        for file in 0..LEFTOVER_FILES_PER_DIRECTORY {
            let path = path.join(format!("item-{file:03}.dat"));
            fs::write(&path, b"contoso")
                .map_err(|error| format!("creating {} failed: {error}", path.display()))?;
        }
    }

    let app = synthetic_app("perf:contoso-scan", "Contoso Scan", app_directory);
    let mut plan = leftover_snapshot_plan_with(&app, &locations);
    plan.registry.clear();
    if plan.paths.is_empty() {
        return Err("leftover fixture produced an empty snapshot plan".to_string());
    }
    let snapshotter = WindowsSnapshotSource::new();
    median_ms(3, || {
        let snapshot = snapshotter
            .capture(&plan)
            .map_err(|error| format!("leftover snapshot failed: {error}"))?;
        let report =
            evaluate_leftover_plan(&app.id, &app.name, &plan, &locations, None, &snapshot, &[]);
        let session = LeftoverPreviewSession::from_report(&report);
        if session.preview().is_empty() {
            return Err("leftover scan produced an empty preview".to_string());
        }
        black_box(session.preview().items.len());
        Ok(())
    })
}

fn measure_backup_restore(root: &Path) -> Result<(f64, f64), String> {
    let locations = synthetic_locations(root);
    let source = root
        .join("program_files")
        .join(format!("Contoso Backup {BACKUP_FILES}"));
    fs::create_dir_all(&source)
        .map_err(|error| format!("creating {} failed: {error}", source.display()))?;
    for index in 0..BACKUP_FILES {
        let path = source.join(format!("file-{index:03}.bin"));
        fs::write(&path, b"contoso backup payload")
            .map_err(|error| format!("creating {} failed: {error}", path.display()))?;
    }
    let marker = source.join("file-000.bin");
    let store = WindowsBackupStore::with_locations(root.join("backups"), locations);
    let request = BackupRequest {
        app_id: Some("perf:contoso-backup".to_string()),
        app_name: Some("Contoso Backup".to_string()),
        targets: vec![LeftoverTarget::FileSystem(source)],
    };

    let mut backup_samples = Vec::with_capacity(3);
    let mut restore_samples = Vec::with_capacity(3);
    for _ in 0..3 {
        let start = Instant::now();
        let manifest = match store
            .backup(&request)
            .map_err(|error| format!("backup failed: {error}"))?
        {
            BackupRunOutcome::Completed { manifest, .. } => manifest,
            other => {
                return Err(format!(
                    "backup fixture returned unexpected outcome: {other:?}"
                ));
            }
        };
        backup_samples.push(start.elapsed().as_secs_f64() * 1000.0);
        if manifest.entries.len() != 1 {
            return Err("backup fixture did not capture exactly one target".to_string());
        }

        let start = Instant::now();
        let report = store
            .restore(&manifest.id, false)
            .map_err(|error| format!("restore failed: {error}"))?;
        restore_samples.push(start.elapsed().as_secs_f64() * 1000.0);
        if report.restored_count != 1 {
            return Err("restore fixture did not restore exactly one target".to_string());
        }
        if fs::read(&marker).map_err(|error| format!("reading restored marker failed: {error}"))?
            != b"contoso backup payload"
        {
            return Err("restore fixture produced unexpected file contents".to_string());
        }
    }
    backup_samples.sort_by(f64::total_cmp);
    restore_samples.sort_by(f64::total_cmp);
    Ok((
        backup_samples[backup_samples.len() / 2],
        restore_samples[restore_samples.len() / 2],
    ))
}
