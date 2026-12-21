//! The command-line program of RattleCraft.
//!
//! `rattlecraft-cli --help` shows all subcommands. The page `docs/studio5/cli.md` describes
//! them.
//!
//! Exit codes: 0 = success, 1 = an operation failed, 2 = wrong use of the program, 3 = an input
//! cannot be read, 4 = an output cannot be written.

#![forbid(unsafe_code)]

use std::process::ExitCode;

#[path = "rattlecraft_cli/args.rs"]
mod args;
#[path = "rattlecraft_cli/batch.rs"]
mod batch;
#[path = "rattlecraft_cli/chain.rs"]
mod chain;
#[path = "rattlecraft_cli/commands.rs"]
mod commands;
#[path = "rattlecraft_cli/control.rs"]
mod control;
#[path = "rattlecraft_cli/help.rs"]
mod help;
#[path = "rattlecraft_cli/window.rs"]
mod window;

fn main() -> ExitCode {
    let mut arguments = Vec::new();
    for argument in std::env::args_os().skip(1) {
        match argument.into_string() {
            Ok(text) => arguments.push(text),
            Err(other) => {
                eprintln!("error: the argument {} is not valid UTF-8", other.display());
                return ExitCode::from(args::USAGE);
            }
        }
    }
    // The main thread of a Windows program has a small stack, and some filters need more.
    let worker = std::thread::Builder::new()
        .name("cli".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || commands::run(&arguments));
    match worker.map(std::thread::JoinHandle::join) {
        Ok(Ok(Ok(()))) => ExitCode::SUCCESS,
        Ok(Ok(Err(error))) => {
            if !error.message.is_empty() {
                eprintln!("error: {}", error.message);
            }
            ExitCode::from(error.code)
        }
        // The panic message is on stderr already.
        Ok(Err(_)) => ExitCode::from(args::FAILED),
        Err(e) => {
            eprintln!("error: cannot start a thread: {e}");
            ExitCode::from(args::FAILED)
        }
    }
}
