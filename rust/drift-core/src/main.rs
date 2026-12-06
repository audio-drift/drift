//! `drift-core`: the Rust side of the A/B parity harness and benchmark.
//!
//! ```text
//! drift-core parity <case.json> [--simd]    JSON lines, as legacy_driver prints them
//! drift-core bench <dir> <iterations> [--simd]
//! drift-core unicode                        per code point: lower, fold, whitespace
//! ```
#![forbid(unsafe_code)]

mod cli;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("parity") if args.len() >= 3 => cli::parity::run(&args[2], args.iter().any(|a| a == "--simd")),
        Some("bench") if args.len() >= 4 => {
            let iterations = args[3].parse().unwrap_or(1);
            cli::bench::run(&args[2], iterations, args.iter().any(|a| a == "--simd"))
        }
        Some("unicode") => {
            cli::unicode();
            Ok(())
        }
        _ => Err("usage: drift-core parity <case> | bench <dir> <n> [--simd] | unicode".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}
