//! Lightweight console shim (`unis.com`) installed beside GUI-subsystem `unis.exe`.
//!
//! Because Windows `PATHEXT` resolves `.COM` before `.EXE`, typing `unis ...` in PowerShell or
//! cmd launches this console shim, which runs `unis.exe` synchronously with inherited stdio and
//! forwards its exit code. Launching `unis` with no arguments starts the GUI detached so the
//! terminal prompt returns immediately.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let current = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("unis: cannot resolve executable path: {error}");
            return ExitCode::from(1);
        }
    };
    let target = sibling_gui_exe(&current);
    run_target(&target, &args)
}

/// Resolve the sibling `unis.exe` beside the shim executable.
fn sibling_gui_exe(current_exe: &Path) -> PathBuf {
    current_exe.with_file_name("unis.exe")
}

/// Forward execution to `target`: detached when starting GUI (no args), synchronous for CLI args.
fn run_target(target: &Path, args: &[OsString]) -> ExitCode {
    if !target.is_file() {
        eprintln!("unis: sibling executable not found: {}", target.display());
        return ExitCode::from(1);
    }

    if args.is_empty() {
        match Command::new(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(_) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("unis: failed to start {}: {error}", target.display());
                ExitCode::from(1)
            }
        }
    } else {
        match Command::new(target)
            .args(args)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
        {
            Ok(status) => {
                let code = status.code().unwrap_or(1);
                ExitCode::from((code & 0xff) as u8)
            }
            Err(error) => {
                eprintln!("unis: failed to run {}: {error}", target.display());
                ExitCode::from(1)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_sibling_unis_exe() {
        let shim = PathBuf::from(r"C:\Program Files\unis\unis.com");
        assert_eq!(
            sibling_gui_exe(&shim),
            PathBuf::from(r"C:\Program Files\unis\unis.exe")
        );
    }

    #[test]
    fn missing_target_returns_error_exit_code() {
        let missing = PathBuf::from(r"C:\nonexistent-unis-test\unis.exe");
        assert_eq!(
            run_target(&missing, &[OsString::from("--version")]),
            ExitCode::from(1)
        );
    }
}
