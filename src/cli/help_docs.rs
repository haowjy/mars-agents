//! The user docs on disk, for `-h` and warnings to point at. They ship as files next to the
//! binary (npm: `docs/` beside `mars`; wheel: `<prefix>/share/mars-agents/docs/`), so they match
//! the installed version, and nothing here writes them. A build with no docs beside it
//! (`cargo install`, a dev build) prints `-h` without the footer.

use std::path::{Path, PathBuf};

use clap::Command;

/// What `mars -h` says the topics are, as (topic, page).
const TOPICS: &[(&str, &str)] = &[
    ("getting started", "README.md"),
    ("installing and updating packages", "packages.md"),
    (
        "your own agents, skills, MCP servers and hooks",
        "project-items.md",
    ),
    ("choosing an agent's models", "config/choosing-models.md"),
    ("changing an agent for your project", "agent-settings.md"),
    ("installing for yourself (`--user`)", "cli/user-level.md"),
    ("using Mars with Meridian", "with-meridian.md"),
    ("fixing problems", "troubleshooting.md"),
    ("writing and publishing a package", "publishing.md"),
    ("every command and flag", "cli/commands.md"),
    ("mars.toml reference", "config/mars-toml.md"),
    ("agent and skill files", "config/schema-v1.md"),
    ("MCP servers and hooks", "config/mcp-and-hooks.md"),
    ("retired keys and warnings", "config/retired-keys.md"),
];

/// The page that teaches a top-level command; commands not listed use the command reference.
fn page_for(command: &str) -> &'static str {
    match command {
        "init" | "link" | "unlink" | "list" => "README.md",
        "add" | "remove" | "sync" | "upgrade" | "outdated" | "rename" | "override" => "packages.md",
        "adopt" => "project-items.md",
        "resolve" | "doctor" | "repair" | "why" | "cache" => "troubleshooting.md",
        "version" | "check" | "build" => "publishing.md",
        "validate" => "config/schema-v1.md",
        "models" => "config/choosing-models.md",
        "agents" => "agent-settings.md",
        "skills" => "config/skill-compilation.md",
        _ => "cli/commands.md",
    }
}

/// The docs folder this binary shipped with: `docs/` beside it, else
/// `../share/mars-agents/docs`. `README.md` marks it, so an unrelated `docs` folder in a `bin`
/// directory is not taken for it.
pub fn locate() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let beside = exe.parent()?;
    [
        beside.join("docs"),
        beside.join("../share/mars-agents/docs"),
    ]
    .into_iter()
    .filter_map(|folder| folder.canonicalize().ok())
    .find(|folder| folder.join("README.md").is_file())
}

/// Adds the docs footer to the root and to every command, each ending its own `after_help`.
pub fn with_footers(mut cmd: Command, docs: &Path) -> Command {
    let map = TOPICS
        .iter()
        .map(|(topic, page)| format!("  {topic}: {page}"))
        .collect::<Vec<_>>()
        .join("\n");
    cmd = cmd.after_help(format!(
        "Docs: {}\nRead a page when you need it:\n{map}",
        docs.display()
    ));
    for sub in cmd.get_subcommands_mut() {
        footer_all(sub, &docs.join(page_for(sub.get_name())));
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
