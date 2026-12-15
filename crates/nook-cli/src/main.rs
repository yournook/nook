//! Command-line interface for nook.

use clap::Parser;
use nook_core::logging::{self, LogSink};

#[derive(Debug, Parser)]
#[command(name = "nook", version = nook_core::VERSION, about)]
struct Cli {}

fn main() -> anyhow::Result<()> {
    let _cli = Cli::parse();
    logging::init(LogSink::Stderr)?;
    Ok(())
}
