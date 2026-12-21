//! The host system calls that rustix lacks, for macOS and Linux: making a FIFO (`mkfifo`) and launchd socket activation (`launch_activate_socket`).

use std::process::ExitCode;

use clap::Parser;

#[derive(Parser)]
#[command(name = "kae-spectra-sys", version, about)]
struct Cli {}

fn main() -> ExitCode {
    let Cli {} = Cli::parse();
    ExitCode::SUCCESS
}
