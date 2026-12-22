//! Zia CLI binary entrypoint (`zia`).
//!
//! Enforces `#![forbid(unsafe_code)]` per the Zia PRD memory-safety requirement.

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::process::ExitCode;

use zia_core::Runtime;
use zia_ops::install_core;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "\
Zia - Pure-Rust JavaScript & TypeScript runtime

Usage:
  zia run <file>       Execute a JavaScript file
  zia eval <code>      Evaluate inline JavaScript
  zia --version, -V    Print version information
  zia --help, -h       Print this help message";

enum Command {
    Run(String),
    Eval(String),
    Version,
    Help,
}

fn parse_args(args: Vec<String>) -> Result<Command, String> {
    let mut iter = args.into_iter();
    let Some(cmd) = iter.next() else {
        return Err("missing command".to_string());
    };

    match cmd.as_str() {
        "--version" | "-V" => Ok(Command::Version),
        "--help" | "-h" => Ok(Command::Help),
        "run" => match iter.next() {
            Some(path) => Ok(Command::Run(path)),
            None => Err("missing file path for `zia run`".to_string()),
        },
        "eval" => match iter.next() {
            Some(code) => Ok(Command::Eval(code)),
            None => Err("missing code argument for `zia eval`".to_string()),
        },
        other => Err(format!("unknown command: {other}")),
    }
}

fn execute_source(source: &str) -> ExitCode {
    let mut rt = Runtime::new();
    install_core(&mut rt);
    match rt.eval_script(source) {
        Ok(_) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let command = match parse_args(args) {
        Ok(cmd) => cmd,
        Err(msg) => {
            eprintln!("error: {msg}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    match command {
        Command::Version => {
            println!("zia {VERSION}");
            ExitCode::SUCCESS
        }
        Command::Help => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Command::Run(path) => match fs::read_to_string(&path) {
            Ok(source) => execute_source(&source),
            Err(err) => {
                eprintln!("error: failed to read '{path}': {err}");
                ExitCode::from(1)
            }
        },
        Command::Eval(code) => execute_source(&code),
    }
}
