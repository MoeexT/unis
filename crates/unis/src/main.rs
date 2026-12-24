fn main() -> anyhow::Result<()> {
    let mut args = std::env::args();
    let _program = args.next();
    let rest: Vec<String> = args.collect();

    if rest.is_empty() {
        unis_ui::run();
        Ok(())
    } else {
        unis_cli::run(rest)
    }
}
