//! Repository checks, run as `cargo xtask <command>`.

mod check_context;
mod check_layers;
mod check_specs;
mod json;
mod layers;
mod repo;
mod rust_symbols;
mod sha256;

use repo::Log;
use std::io::{stderr, stdout};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage: cargo xtask <command>

  check                               run the three checks below
  check-layers [--edges]              crate and module dependencies; --edges lists the imports
  check-context [--base <ref>]        links and names in Markdown (default base: origin/main)
  check-specs [--all] [--verify]      Quint specs against the code they model; --all simulates
                                      unchanged ones too, --verify adds Apalache (needs Java)
                                      to each one simulated
  spec-approve <name> [--no-verify]   record that a spec describes the code as it is now";

enum Command {
    All,
    Layers { edges: bool },
    Context { base: Option<String> },
    Specs(check_specs::Options),
    Approve { name: Option<String>, verify: bool },
}

fn parse(args: &[String]) -> Option<Command> {
    let (command, args) = args.split_first()?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    Some(match (command.as_str(), args.as_slice()) {
        ("check", []) => Command::All,
        ("check-layers", []) => Command::Layers { edges: false },
        ("check-layers", ["--edges"]) => Command::Layers { edges: true },
        ("check-context", []) => Command::Context { base: None },
        ("check-context", ["--base", base]) => Command::Context {
            base: Some(base.to_string()),
        },
        ("check-specs", flags) => {
            let mut options = check_specs::Options::default();
            for flag in flags {
                match *flag {
                    "--all" => options.all = true,
                    "--verify" => options.verify = true,
                    _ => return None,
                }
            }
            Command::Specs(options)
        }
        ("spec-approve", args) => {
            let (flags, names): (Vec<&str>, Vec<&str>) =
                args.iter().partition(|arg| arg.starts_with('-'));
            if names.len() > 1 || flags.iter().any(|flag| *flag != "--no-verify") {
                return None;
            }
            Command::Approve {
                name: names.first().map(|name| name.to_string()),
                verify: flags.is_empty(),
            }
        }
        _ => return None,
    })
}

fn run(command: Command, root: &Path) -> bool {
    let (mut out, mut err) = (stdout(), stderr());
    let mut log = Log::new(&mut out, &mut err);
    let mut passed = true;
    let mut finish = |name: &str, result: Result<bool, String>| match result {
        Ok(ok) => passed &= ok,
        Err(error) => {
            eprintln!("{name}: {error}");
            passed = false;
        }
    };
    match command {
        Command::All => {
            finish("check-layers", check_layers::run(root, false, &mut log));
            finish("check-context", check_context::run(root, None, &mut log));
            let options = check_specs::Options::default();
            let quint = check_specs::Quint::from_env();
            let specs = check_specs::run(root, options, &quint, &mut log);
            finish("check:specs", specs);
        }
        Command::Layers { edges } => {
            finish("check-layers", check_layers::run(root, edges, &mut log));
        }
        Command::Context { base } => {
            let result = check_context::run(root, base.as_deref(), &mut log);
            finish("check-context", result);
        }
        Command::Specs(options) => {
            let quint = check_specs::Quint::from_env();
            let result = check_specs::run(root, options, &quint, &mut log);
            finish("check:specs", result);
        }
        Command::Approve { name, verify } => {
            let quint = check_specs::Quint::from_env();
            let result = check_specs::approve(root, name.as_deref(), verify, &quint, &mut log);
            finish("spec:approve", result);
        }
    }
    passed
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("-h" | "--help")) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let Some(command) = parse(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    // Read when it runs: a build cache may share this binary between worktrees, so a path compiled
    // in could be another checkout's.
    let Some(package) = std::env::var_os("CARGO_MANIFEST_DIR").map(PathBuf::from) else {
        eprintln!("xtask: run this as `cargo xtask`");
        return ExitCode::from(2);
    };
    let root = package
        .parent()
        .expect("the package is one folder below the root");
    if run(command, root) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
