//! The user docs on disk, for `-h` to point at. They are embedded in the binary (`build.rs`) and
//! written once per version to `<mars home>/docs/<version>/`; only a help request pays for it.

use std::path::{Path, PathBuf};

use clap::Command;

mod shipped {
    include!(concat!(env!("OUT_DIR"), "/shipped_docs.rs"));
}

/// What `mars -h` says the topics are, as (topic, page).
const TOPICS: &[(&str, &str)] = &[
    ("every command and flag", "cli/commands.md"),
    ("mars.toml reference", "config/mars-toml.md"),
    ("choosing an agent's models", "config/choosing-models.md"),
    ("agent profile fields", "config/agent-profiles.md"),
    ("skills", "config/skill-compilation.md"),
    ("MCP servers and hooks", "config/mcp-and-hooks.md"),
    ("the user level (`--user`)", "cli/user-level.md"),
    ("writing and building plugins", "plugin-authoring.md"),
    ("the schema, retired keys", "config/schema-v1.md"),
];

/// The page that teaches a top-level command; commands not listed use the command reference.
fn page_for(command: &str) -> &'static str {
    match command {
        "sync" | "add" | "remove" | "upgrade" | "override" | "link" | "unlink" => {
            "config/mars-toml.md"
        }
        "models" => "config/choosing-models.md",
        "agents" => "config/agent-profiles.md",
        "skills" => "config/skill-compilation.md",
        "build" => "plugin-authoring.md",
        "check" | "validate" => "config/schema-v1.md",
        _ => "cli/commands.md",
    }
}

/// Adds the docs footer to the root and to every command that has no `after_help` of its own.
/// Returns the command unchanged when the docs cannot be located, or written: a help request
/// then says so on stderr and still prints.
pub fn with_footers(mut cmd: Command) -> Command {
    let Some(home) = crate::platform::home::mars_home() else {
        return cmd;
    };
    let folder = home.join("docs").join(env!("CARGO_PKG_VERSION"));
    if let Err(error) = ensure_written(&folder) {
        eprintln!(
            "note: could not write the docs to {}: {error}",
            folder.display()
        );
        return cmd;
    }
    let map = TOPICS
        .iter()
        .map(|(topic, page)| format!("  {topic}: {page}"))
        .collect::<Vec<_>>()
        .join("\n");
    cmd = cmd.after_help(format!(
        "Docs: {}\nRead a page when you need it:\n{map}",
        folder.display()
    ));
    for sub in cmd.get_subcommands_mut() {
        footer_all(sub, &folder.join(page_for(sub.get_name())));
    }
    cmd
}

/// A `Docs:` line at the end of a command's `after_help` and its subcommands'.
fn footer_all(cmd: &mut Command, page: &Path) {
    let line = format!("Docs: {}", page.display());
    let text = match cmd.get_after_help() {
        Some(own) => format!("{own}\n\n{line}"),
        None => line,
    };
    *cmd = std::mem::take(cmd).after_help(text);
    for sub in cmd.get_subcommands_mut() {
        footer_all(sub, page);
    }
}

/// Writes the docs into `folder` unless it exists. The files go to a sibling temp folder that
/// is renamed into place, so a reader sees all of the folder or none of it, and the loser of a
/// race finds the winner's folder and leaves it be.
fn ensure_written(folder: &Path) -> std::io::Result<()> {
    if folder.is_dir() {
        return Ok(());
    }
    let parent = folder.parent().expect("a docs folder has a parent");
    std::fs::create_dir_all(parent)?;
    let staging = tempfile::Builder::new()
        .prefix(".tmp-docs")
        .tempdir_in(parent)?;
    for (relative, bytes) in shipped::FILES {
        let path: PathBuf = staging.path().join(relative);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, bytes)?;
    }
    match std::fs::rename(staging.path(), folder) {
        Err(error) if !folder.is_dir() => Err(error),
        _ => Ok(()),
    }
}

/// Whether the arguments ask for help, which is the only time the docs are written.
pub fn is_help_request(args: &[String]) -> bool {
    args.iter()
        .skip(1)
        .take_while(|arg| *arg != "--")
        .any(|arg| matches!(arg.as_str(), "-h" | "--help" | "help"))
}
