//! Repository automation, run as `cargo xtask <command>`.

mod bundle;
mod icon;

use std::error::Error;

const HELP: &str = "\
Usage: cargo xtask <command>

Commands:
  bundle-mac [--install] [-- <cargo build arguments>]
      Build the desktop app in release mode and assemble an unsigned
      `target/bundle/Photo Workflow Lab.app` for local use on this Mac.
      --install also replaces `~/Applications/Photo Workflow Lab.app`.
      Arguments after `--` go to `cargo build`, e.g.
      `-- --features diagnostics-overlay`.

The bundle is for local testing only; binary distribution is blocked until
the Slint and rawler obligations in docs/legal/dependency-policy.md are met.";

fn main() {
    if let Err(error) = run(std::env::args().skip(1).collect()) {
        eprintln!("xtask error: {error}");
        std::process::exit(1);
    }
}

fn run(arguments: Vec<String>) -> Result<(), Box<dyn Error>> {
    let mut arguments = arguments.into_iter();
    match arguments.next().as_deref() {
        Some("bundle-mac") => bundle::run(bundle::Options::parse(arguments)?),
        None | Some("-h" | "--help" | "help") => {
            println!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command `{other}`\n\n{HELP}").into()),
    }
}
