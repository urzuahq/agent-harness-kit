//! `agent-harness-kit`: the guardrails of an agent host, on top of `urzua`. It
//! runs `urzua` as a process with JSON in and out and links none of its crates.

mod cli;
mod harness;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    cli::run(&args)
}
