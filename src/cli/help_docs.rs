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
    ("every agent field", "config/agent-profiles.md"),
    ("every skill field", "config/skill-compilation.md"),
    ("what each harness gets", "config/agent-compilation.md"),
    ("JSON output", "cli/json-output.md"),
    ("MCP servers and hooks", "config/mcp-and-hooks.md"),
    ("retired keys and warnings", "config/retired-keys.md"),
];

/// Where a command's `-h` points: the task page that teaches it, as (command path, page, section
/// heading). A command takes the longest listed prefix of its path. Any other command points at
/// its own section of the command reference.
const COMMAND_PAGES: &[(&str, &str, &str)] = &[
    ("init", "README.md", "Install and set up a project"),
    ("add", "packages.md", "Add a package"),
    ("remove", "packages.md", "Remove a package"),
    ("list", "packages.md", "See what you installed"),
    ("why", "packages.md", "See what you installed"),
    ("validate", "troubleshooting.md", "`mars validate`"),
    ("upgrade", "packages.md", "Pin, update and bump versions"),
    ("outdated", "packages.md", "Pin, update and bump versions"),
    (
        "rename",
        "packages.md",
        "When two packages ship the same name",
    ),
    (
        "override",
        "packages.md",
        "When two packages ship the same name",
    ),
    (
        "adopt",
        "project-items.md",
        "Bring a file you already have under Mars",
    ),
    ("doctor", "troubleshooting.md", "`mars doctor`"),
    ("repair", "troubleshooting.md", "`mars repair`"),
    ("models refresh", "cli/commands.md", "`mars models`"),
    (
        "models alias",
        "config/choosing-models.md",
        "The one-command path",
    ),
    (
        "models aliases",
        "config/choosing-models.md",
        "See the result",
    ),
    ("agents show", "config/choosing-models.md", "See the result"),
    (
        "agents set",
        "config/choosing-models.md",
        "The one-command path",
    ),
    ("resolve", "config/retired-keys.md", "`mars resolve`"),
    ("version", "publishing.md", "Check it, then release it"),
    ("check", "publishing.md", "Check it, then release it"),
    (
        "build plugin",
        "publishing.md",
        "Build plugins for harness marketplaces",
    ),
];

/// The page and section heading for the command at `path` (`["models", "prompting"]`).
fn page_for(path: &[&str]) -> (&'static str, String) {
    let joined = path.join(" ");
    let listed = COMMAND_PAGES
        .iter()
        .filter(|(prefix, _, _)| joined == *prefix || joined.starts_with(&format!("{prefix} ")))
        .max_by_key(|(prefix, _, _)| prefix.len());
    if let Some((_, page, heading)) = listed {
        return (page, (*heading).to_owned());
    }
    let heading = match path[0] {
        "agents" | "skills" => "`mars agents` and `mars skills`".to_owned(),
        _ => format!("`mars {joined}`"),
    };
    ("cli/commands.md", heading)
}

/// The docs folder this binary shipped with: `docs/` beside it, else
/// `../share/mars-agents/docs`, else `../../share/mars-agents/docs`. `README.md` marks it, so an unrelated `docs` folder in a `bin`
/// directory is not taken for it.
pub fn locate() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let beside = exe.parent()?;
    [
        beside.join("docs"),
        beside.join("../share/mars-agents/docs"),
        // Windows `pip install --user`: scripts in `<userbase>\PythonXY\Scripts`, data in `<userbase>`.
        beside.join("../../share/mars-agents/docs"),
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
        footer_all(sub, &mut vec![], docs);
    }
    cmd
}

/// A `Docs:` line at the end of a command's `after_help`, then the same for its subcommands.
fn footer_all(cmd: &mut Command, path: &mut Vec<String>, docs: &Path) {
    if cmd.is_hide_set() {
        return;
    }
    path.push(cmd.get_name().to_owned());
    let (page, heading) = page_for(&path.iter().map(String::as_str).collect::<Vec<_>>());
    let line = format!(
        "Docs: {} (section \"{heading}\")",
        docs.join(page).display()
    );
    let text = match cmd.get_after_help() {
        Some(own) => format!("{own}\n\n{line}"),
        None => line,
    };
    *cmd = std::mem::take(cmd).after_help(text);
    for sub in cmd.get_subcommands_mut() {
        footer_all(sub, path, docs);
    }
    path.pop();
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn docs_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("docs")
    }

    fn has_heading(page: &str, heading: &str) -> bool {
        let text = std::fs::read_to_string(docs_dir().join(page))
            .unwrap_or_else(|_| panic!("page `{page}` is missing from docs/"));
        text.lines()
            .any(|line| line.trim_start_matches('#').trim() == heading && line.starts_with('#'))
    }

    fn paths(cmd: &Command, prefix: &[String], out: &mut Vec<Vec<String>>) {
        for sub in cmd.get_subcommands().filter(|sub| !sub.is_hide_set()) {
            let mut path = prefix.to_vec();
            path.push(sub.get_name().to_owned());
            out.push(path.clone());
            paths(sub, &path, out);
        }
    }

    #[test]
    fn every_pointer_names_a_page_and_heading_that_exist() {
        for (_, page) in TOPICS {
            assert!(docs_dir().join(page).is_file(), "topic page {page}");
        }
        let mut all = vec![];
        paths(&crate::cli::Cli::command(), &[], &mut all);
        assert!(!all.is_empty());
        for path in all {
            let words = path.iter().map(String::as_str).collect::<Vec<_>>();
            let (page, heading) = page_for(&words);
            assert!(
                has_heading(page, &heading),
                "`mars {}` -> {page}: {heading}",
                words.join(" ")
            );
        }
        for (_, page, heading) in COMMAND_PAGES {
            assert!(has_heading(page, heading), "{page}: {heading}");
        }
    }

    #[test]
    fn a_subcommand_points_at_a_page_that_names_it() {
        let mut all = vec![];
        paths(&crate::cli::Cli::command(), &[], &mut all);
        for path in all {
            let words = path.iter().map(String::as_str).collect::<Vec<_>>();
            let (page, _) = page_for(&words);
            let text = std::fs::read_to_string(docs_dir().join(page)).unwrap();
            assert!(
                text.contains(&format!("mars {}", words.join(" "))) || page == "cli/commands.md",
                "`mars {}` -> {page}, which never names it",
                words.join(" ")
            );
        }
    }
}
