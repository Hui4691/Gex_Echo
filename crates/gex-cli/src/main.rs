//! Intentionally separate from the installed Python launcher.
use std::{env, path::Path, process::ExitCode};

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [command] if command == "--version" => println!("gex-rs {}", env!("CARGO_PKG_VERSION")),
        [command] if command == "--help" || command == "-h" => {
            println!(
                "gex-rs inspect <snapshot.sqlite>\nCheck a standalone, offline SQLite backup. Never use a live project database."
            );
        }
        [cmd, path] if cmd == "inspect" => match gex_storage::inspect(Path::new(path)) {
            Ok(report) => println!("{report}"),
            Err(code) => {
                eprintln!("{code}");
                return ExitCode::FAILURE;
            }
        },
        _ => {
            eprintln!("Usage: gex-rs inspect <snapshot.sqlite> | --version | --help");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
