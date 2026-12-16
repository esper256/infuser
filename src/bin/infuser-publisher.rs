//! Portable Unix publisher entry point. Hosting/operator commands stay in infuser.
use anyhow::{Result, bail};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if infuser::publisher::show_help(&args) {
        return Ok(());
    }
    match args.first().map(String::as_str) {
        Some("sdk") => infuser::publisher::sdk::command(&args).await,
        Some("connect") => infuser::publisher::connect(&args).await,
        Some("publish" | "unpublish") => infuser::publisher::run(&args).await,
        Some("validate-game") => infuser::publisher::validate_game(&args),
        Some("version" | "--version" | "-V") => {
            println!("Infuser publisher {}", infuser::BUILD_SHA);
            Ok(())
        }
        None | Some("help" | "--help" | "-h") => {
            infuser::publisher::publisher_usage();
            Ok(())
        }
        Some(command) => bail!("unknown publishing command: {command}; use --help"),
    }
}
