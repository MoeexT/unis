//! Command-line interface for unis.

use anyhow::bail;
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "unis", version, about = "Windows uninstall utility")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List installed applications.
    List {
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
        /// Include system components and updates.
        #[arg(long)]
        all: bool,
    },
    /// Uninstall an application.
    Uninstall {
        /// Application id or name.
        target: String,
        /// Do not ask for confirmation.
        #[arg(long)]
        silent: bool,
        /// Show what would happen without changing the system.
        #[arg(long)]
        dry_run: bool,
    },
    /// Scan for leftovers of an application.
    Scan {
        /// Application id or name.
        target: String,
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Restore a previous cleanup from the quarantine.
    Restore {
        /// Backup identifier shown by `scan`.
        backup_id: String,
    },
}

/// Run the CLI with arguments that do not include the program name.
pub fn run(args: impl IntoIterator<Item = String>) -> anyhow::Result<()> {
    let cli = Cli::parse_from(std::iter::once("unis".to_string()).chain(args));
    match cli.command {
        Command::List { json, all } => {
            let apps: Vec<_> = unis_app::list_installed()?
                .into_iter()
                .filter(|app| all || (!app.system_component && !app.is_update))
                .collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&apps)?);
            } else {
                for app in apps {
                    println!(
                        "{}\t{}\t{}",
                        app.name,
                        app.version.as_deref().unwrap_or("-"),
                        app.publisher.as_deref().unwrap_or("-"),
                    );
                }
            }
            Ok(())
        }
        Command::Uninstall { .. } | Command::Scan { .. } | Command::Restore { .. } => {
            bail!("not implemented yet")
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    fn parse(args: &[&str]) -> Cli {
        let args = std::iter::once("unis").chain(args.iter().copied());
        Cli::try_parse_from(args).expect("valid command line")
    }

    #[test]
    fn parses_list_json() {
        let cli = parse(&["list", "--json"]);
        assert!(matches!(
            cli.command,
            Command::List {
                json: true,
                all: false
            }
        ));
    }

    #[test]
    fn parses_list_all() {
        let cli = parse(&["list", "--all"]);
        assert!(matches!(
            cli.command,
            Command::List {
                json: false,
                all: true
            }
        ));
    }

    #[test]
    fn parses_uninstall_flags() {
        let cli = parse(&["uninstall", "Contoso App", "--silent", "--dry-run"]);
        match cli.command {
            Command::Uninstall {
                target,
                silent,
                dry_run,
            } => {
                assert_eq!(target, "Contoso App");
                assert!(silent);
                assert!(dry_run);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn rejects_unknown_subcommand() {
        let result = Cli::try_parse_from(["unis", "remove", "Contoso"]);
        assert!(result.is_err());
    }
}
