// Release builds use the Windows GUI subsystem so double-clicking `unis.exe`
// never flashes a console window. CLI invocations either arrive through the
// sibling `unis.com` console shim or attach to the parent console directly.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::Write as _;

fn main() {
    let mut args = std::env::args();
    let _program = args.next();
    let rest: Vec<String> = args.collect();

    if rest.is_empty() {
        unis_ui::run();
        return;
    }

    let _ = unis_app::attach_parent_console();

    let exit_code = if rest.first().map(String::as_str) == Some(unis_app::ELEVATED_FLAG) {
        run_elevated_helper(&rest[1..])
    } else if rest.first().map(String::as_str) == Some(unis_app::ELEVATED_CLEANUP_FLAG) {
        run_elevated_cleanup_helper(&rest[1..])
    } else if rest.first().map(String::as_str) == Some(unis_app::ICON_WORKER_FLAG) {
        run_icon_worker(&rest[1..])
    } else {
        match unis_cli::run(rest) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("error: {error:#}");
                1
            }
        }
    };
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::process::exit(exit_code as i32);
}

fn run_elevated_helper(args: &[String]) -> u32 {
    let [request_path] = args else {
        eprintln!("usage: unis --elevated <request-file>");
        return 2;
    };
    match unis_app::run_elevated_request(std::path::Path::new(request_path)) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("elevated helper failed: {error}");
            1
        }
    }
}

fn run_elevated_cleanup_helper(args: &[String]) -> u32 {
    let [request_path] = args else {
        eprintln!("usage: unis --elevated-cleanup <request-file>");
        return 2;
    };
    match unis_app::run_elevated_cleanup_request(std::path::Path::new(request_path)) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("elevated cleanup helper failed: {error}");
            1
        }
    }
}

fn run_icon_worker(args: &[String]) -> u32 {
    let [source_path, output_path] = args else {
        eprintln!("usage: unis --icon-worker <source-file> <output-file>");
        return 2;
    };
    match unis_app::run_icon_worker(
        std::path::Path::new(source_path),
        std::path::Path::new(output_path),
    ) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("icon worker failed: {error}");
            1
        }
    }
}
