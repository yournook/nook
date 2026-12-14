//! Command-line interface for nook.

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "nook", version = nook_core::VERSION, about)]
struct Cli {}

fn main() {
    let _cli = Cli::parse();
}
