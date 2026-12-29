//! How the files Mars writes in a target name the directory a hook or MCP server is installed in:
//! the one place that knows about absolute paths, the lookup, shell quoting and Windows. Renderers
//! are given a text for the token, or an entry that is already finished.
//!
//! A project that opted in (`config::is_portable`) gets entries that are the same on every
//! machine, in the form its target's row names ([`DirForm`]); any other gets the absolute path.

use mars_schema::hooks::targets::Target;
use mars_schema::hooks::{HOOK_DIR_TOKEN, HookOutput};
use mars_schema::mcp_server::McpTransport;
use mars_schema::ordered::OrderedValue;

use super::lower_mcp_servers;
use crate::compiler::mcp::ParsedMcpItem;
use crate::layout::Layout;
use crate::target::{DirForm, McpDirs, McpServerEntry, TargetSpec};

/// Prints where `$1`, a path relative to the project, is. It walks up from the working directory
/// to the top of the checkout, then from the same place in the main checkout, because a linked
/// worktree may hold no installed copies. A folder counts only when it is a Mars project too:
/// without that, a file of the same name in an unrelated parent folder would run. A miss prints a
/// path that cannot exist, so the command fails as it does for any missing file.
///
/// It must hold no `'` (it is written inside single quotes) and no `${` (Claude expands that in
/// `.mcp.json`).
const LOOKUP: &str = r#"p=$1; f() { d=$1; while :; do [ -e "$d/$p" ] && [ -f "$d/mars.toml" ] && { printf %s "$d/$p"; exit; }; [ -e "$d/.git" ] || [ "$d" = / ] && return; d=$(dirname "$d"); done; }; f "$PWD"; m=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null) && f "$(dirname "$(dirname "$m")/$(git rev-parse --show-prefix)x")"; printf %s "/not-installed/$p""#;

/// Stands for the directory in the arguments of a wrapped server. Each harness expands its own
/// `${VAR}` in them first, so they reach the wrapper as arguments and are filled in there.
const SERVER_MARKER: &str = "@MARS_MCP_DIR@";

/// Appended to a generated TypeScript hook, whose commands keep the token until it loads. Its
/// imports are its own, so it needs nothing of the file it ends.
const FIND_BESIDE_FILE: &str = r#"
// This file is the same on every machine, so it finds the hook's own folder from where it is, or
// from the same place in the main checkout when a git worktree holds no copy.
import nodeChild from "node:child_process";
import nodeFs from "node:fs";
import nodePath from "node:path";
import { fileURLToPath } from "node:url";

function findHookDir(): string {
  const here = nodePath.dirname(fileURLToPath(import.meta.url));
  const beside = nodePath.join(here, "..", "hooks", HOOK.name);
  if (nodeFs.existsSync(beside)) return beside;
  const git = (...args: string[]) =>
    nodeChild
      .execFileSync("git", ["rev-parse", ...args], { cwd: here, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], windowsHide: true })
      .replace(/\r?\n$/, "");
  try {
    const main = nodePath.dirname(git("--path-format=absolute", "--git-common-dir"));
    const there = nodePath.join(main, git("--show-prefix"), "..", "hooks", HOOK.name);
    if (nodeFs.existsSync(there)) return there;
  } catch {}
  return beside;
}

const HOOK_DIR = findHookDir().replaceAll(nodePath.sep, "/");
HOOK.events = JSON.parse(JSON.stringify(HOOK.events), (_key, value) =>
  typeof value === "string" ? value.replaceAll("${MARS_HOOK_DIR}", () => HOOK_DIR) : value,
);
"#;

pub(crate) struct InstallDirs<'a> {
    layout: &'a Layout,
    portable: bool,
    /// `sh` and `awk` are not on a harness's `PATH` there, so the lookup cannot run.
    windows: bool,
}

/// A hook's output on one target, with its directory filled in.
pub(crate) struct PlacedHook {
    pub output: HookOutput,
    /// What still names a folder of this machine although the project opted in, each as the
    /// warning says it.
    pub machine_paths: Vec<String>,
    /// What a machine that can run the lookup writes, where this one cannot.
    pub elsewhere: Option<HookOutput>,
}

impl PlacedHook {
    fn whole(output: HookOutput) -> Self {
        Self {
            output,
            machine_paths: Vec::new(),
            elsewhere: None,
        }
    }
}

impl<'a> InstallDirs<'a> {
    pub(crate) fn new(layout: &'a Layout, config: &crate::config::Config) -> Self {
        Self {
            layout,
            portable: crate::config::is_portable(layout, config),
            windows: cfg!(windows),
        }
    }

    pub(crate) fn is_portable(&self) -> bool {
        self.portable
    }

    /// The hook installed in `dir`, a path in `target` (`hooks/guard`). `render` takes the text that replaces `${MARS_HOOK_DIR}`.
    pub(crate) fn hook<E>(
        &self,
        dir: &str,
        target: &Target,
        render: impl FnOnce(&str) -> Result<HookOutput, E>,
    ) -> Result<PlacedHook, E> {
        if target.hooks_run_from_target_root() {
            return render(dir).map(PlacedHook::whole);
        }
        let form = crate::target::spec(target.root).map_or(DirForm::Absolute, |row| row.hook_dir);
        if !self.portable || form == DirForm::Absolute {
            return render(&self.absolute(target.root, dir)).map(PlacedHook::whole);
        }
        let mut output = render(HOOK_DIR_TOKEN)?;
        let lookup_runs = !(self.windows && form == DirForm::Lookup);
        let elsewhere = (!lookup_runs).then(|| {
            let mut output = output.clone();
            self.fill(&mut output, dir, target, true);
            output
        });
        let mut machine_paths = self.fill(&mut output, dir, target, lookup_runs);
        if !lookup_runs {
            // Every path is this machine's, and nothing the author changes would help.
            machine_paths.clear();
        }
        Ok(PlacedHook {
            output,
            machine_paths,
            elsewhere,
        })
    }

    /// `item`'s entry, with its files in `dir` of `target`, as `spec`'s harness reads it, before
    /// it is rendered into the file's shape.
    pub(crate) fn server(
        &self,
        spec: &TargetSpec,
        target: &str,
        dir: &str,
        item: &ParsedMcpItem,
    ) -> McpServerEntry {
        if self.windows && spec.mcp_dir == DirForm::Lookup {
            return self.server_as(DirForm::Absolute, spec, target, dir, item);
        }
        self.server_as(spec.mcp_dir, spec, target, dir, item)
    }

    /// What a machine that can run the lookup writes for `item`, where this one cannot.
    pub(crate) fn server_elsewhere(
        &self,
        spec: &TargetSpec,
        target: &str,
        dir: &str,
        item: &ParsedMcpItem,
    ) -> Option<McpServerEntry> {
        (self.portable && self.windows && spec.mcp_dir == DirForm::Lookup)
            .then(|| self.server_as(DirForm::Lookup, spec, target, dir, item))
    }

    fn server_as(
        &self,
        form: DirForm,
        spec: &TargetSpec,
        target: &str,
        dir: &str,
        item: &ParsedMcpItem,
    ) -> McpServerEntry {
        let lower = |dirs| lower_mcp_servers(&[(dirs, item)]).remove(0);
        if !self.portable || !item.uses_dir_token() {
            return lower(spec.mcp_dirs(dir, &self.absolute(target, dir)));
        }
        match form {
            DirForm::Absolute | DirForm::BesideFile => {
                lower(spec.mcp_dirs(dir, &self.absolute(target, dir)))
            }
            DirForm::FromRoot => lower(McpDirs::same(from_root(target, dir))),
            DirForm::Lookup => {
                let marker = unused_marker(item);
                let mut server = lower(McpDirs::same(&marker));
                find_at_start(&mut server.transport, &from_root(target, dir), &marker);
                server
            }
        }
    }

    fn absolute(&self, target: &str, dir: &str) -> String {
        self.layout
            .in_target(target, dir)
            .to_string_lossy()
            .replace('\\', "/")
    }

    /// Replace the token in a rendered hook. Returns what still names a folder of this machine.
    fn fill(
        &self,
        output: &mut HookOutput,
        dir: &str,
        target: &Target,
        lookup_runs: bool,
    ) -> Vec<String> {
        let absolute = self.absolute(target.root, dir);
        let mut machine_paths = Vec::new();
        match output {
            HookOutput::Merge(merged) | HookOutput::Keyed(merged) => {
                let mut fill = Fill {
                    absolute: &absolute,
                    relative: from_root(target.root, dir),
                    lookup_runs,
                    machine_paths: &mut machine_paths,
                };
                for entry in merged.events.values_mut().flatten() {
                    fill.value(entry, "");
                }
            }
            HookOutput::File(files) => {
                let generated = dir
                    .rsplit('/')
                    .next()
                    .and_then(|name| target.generated_path(name));
                for file in &mut files.files {
                    if !file.content.contains(HOOK_DIR_TOKEN) {
                        continue;
                    }
                    if generated.as_ref() == Some(&file.path) {
                        file.content.push_str(FIND_BESIDE_FILE);
                    } else {
                        file.content = file.content.replace(HOOK_DIR_TOKEN, &absolute);
                        machine_paths.push(format!(
                            "`{}/{}`, because its native hook uses `{HOOK_DIR_TOKEN}`; find the \
                             folder from `import.meta.url` there instead",
                            target.root, file.path
                        ));
                    }
                }
            }
        }
        machine_paths.sort();
        machine_paths.dedup();
        machine_paths
    }
}

/// `.codex/hooks/guard`: the installed directory relative to the project.
fn from_root(target: &str, dir: &str) -> String {
    format!("{target}/{dir}")
}

struct Fill<'a> {
    absolute: &'a str,
    relative: String,
    lookup_runs: bool,
    machine_paths: &'a mut Vec<String>,
}

impl Fill<'_> {
    /// Fill `value`, which `key` names. A `command` handler's `command` is the one string a POSIX
    /// shell reads.
    fn value(&mut self, value: &mut OrderedValue, key: &str) {
        match value {
            OrderedValue::String(text) => self.text(text, key),
            OrderedValue::Array(values) => values.iter_mut().for_each(|v| self.value(v, key)),
            OrderedValue::Object(fields) => {
                let runs = matches!(
                    fields.get("type"),
                    Some(OrderedValue::String(kind)) if kind == "command"
                );
                for (key, value) in fields {
                    match value {
                        OrderedValue::String(text) if runs && self.lookup_runs => {
                            match key.as_str() {
                                "command" => self.command(text),
                                // Read on Windows only, where this machine's path is no use.
                                "commandWindows" => {
                                    *text = text.replace(HOOK_DIR_TOKEN, &self.relative)
                                }
                                key => self.text(text, key),
                            }
                        }
                        value => self.value(value, key),
                    }
                }
            }
            _ => {}
        }
    }

    fn command(&mut self, text: &mut String) {
        let lookup = format!("$(sh -c '{LOOKUP}' sh {})", shell_word(&self.relative));
        match fill_shell(text, &lookup) {
            Some(filled) => *text = filled,
            None => {
                *text = text.replace(HOOK_DIR_TOKEN, self.absolute);
                self.machine_paths.push(format!(
                    "a `command` that uses `{HOOK_DIR_TOKEN}` in or after a here-document, \
                     backquotes or `$'…'`; put that command in a script in the hook's folder"
                ));
            }
        }
    }

    fn text(&mut self, text: &mut String, key: &str) {
        if text.contains(HOOK_DIR_TOKEN) {
            *text = text.replace(HOOK_DIR_TOKEN, self.absolute);
            self.machine_paths.push(format!(
                "`{key}`, which no shell reads; use `{HOOK_DIR_TOKEN}` only in `command`"
            ));
        }
    }
}

/// `text` as one shell word.
fn shell_word(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/');
    if text.chars().all(plain) {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// Replace each token in the shell command `text` with the command substitution `lookup`, so that
/// it yields what the path itself would there: in double quotes as it stands, in single quotes by
/// closing them around it, bare in double quotes of its own (a path may hold spaces). `None` when
/// a token follows something whose quoting this does not track.
fn fill_shell(text: &str, lookup: &str) -> Option<String> {
    /// What the scan is in, innermost last.
    enum In {
        /// Unquoted, with the `(` still open in it.
        Command(usize),
        DoubleQuotes,
    }
    let mut out = String::with_capacity(text.len());
    let mut stack = vec![In::Command(0)];
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let nested = stack.len() > 1;
        let inner = stack.last_mut().expect("the outermost command never pops");
        if let Some(after) = rest.strip_prefix(HOOK_DIR_TOKEN) {
            match inner {
                In::Command(_) => out.push_str(&format!("\"{lookup}\"")),
                In::DoubleQuotes => out.push_str(lookup),
            }
            rest = after;
            continue;
        }
        let mut taken = c.len_utf8();
        match (inner, c) {
            (_, '\\') => taken += rest[1..].chars().next().map_or(0, char::len_utf8),
            (In::Command(_), '\'') => {
                let end = rest[1..].find('\'')? + 2;
                out.push_str(&rest[..end].replace(HOOK_DIR_TOKEN, &format!("'\"{lookup}\"'")));
                rest = &rest[end..];
                continue;
            }
            (In::Command(_), '#')
                if text.len() == rest.len()
                    || out.ends_with([' ', '\t', '\n', ';', '&', '|', '(']) =>
            {
                taken = rest.find('\n').unwrap_or(rest.len());
            }
            (_, '`') => return untracked(out, rest),
            (In::Command(_), '<') if rest.starts_with("<<<") => taken = 3,
            (In::Command(_), '<') if rest.starts_with("<<") => return untracked(out, rest),
            (In::Command(_), '$') if rest.starts_with("$'") => return untracked(out, rest),
            (_, '$') if rest.starts_with("$(") => {
                stack.push(In::Command(0));
                taken = 2;
            }
            (In::Command(_), '"') => stack.push(In::DoubleQuotes),
            (In::DoubleQuotes, '"') => {
                stack.pop();
            }
            (In::Command(open), '(') => *open += 1,
            (In::Command(open), ')') if *open > 0 => *open -= 1,
            (In::Command(_), ')') if nested => {
                stack.pop();
            }
            _ => {}
        }
        out.push_str(&rest[..taken]);
        rest = &rest[taken..];
    }
    Some(out)
}

/// The rest of a command [`fill_shell`] cannot follow stays as it is, when it holds no token.
fn untracked(mut out: String, rest: &str) -> Option<String> {
    (!rest.contains(HOOK_DIR_TOKEN)).then(|| {
        out.push_str(rest);
        out
    })
}

/// [`SERVER_MARKER`], made longer while the server's author wrote it themselves.
fn unused_marker(item: &ParsedMcpItem) -> String {
    let mut marker = SERVER_MARKER.to_owned();
    if let McpTransport::Stdio { command, args, .. } = &item.def.transport {
        while std::iter::once(command)
            .chain(args)
            .any(|text| text.contains(&marker))
        {
            marker.insert(1, '_');
        }
    }
    marker
}

/// Start a stdio server through `sh`, which finds the project-relative `path` and puts it where
/// the command and arguments hold `marker`. `awk` writes the command back with every word quoted:
/// a word read back through `$(…)` alone would lose its trailing newlines.
fn find_at_start(transport: &mut McpTransport, path: &str, marker: &str) {
    let McpTransport::Stdio { command, args, .. } = transport else {
        return;
    };
    let script = format!(
        r#"eval "$(D=$({LOOKUP}) awk 'BEGIN{{q=sprintf("%c",39);c="exec";for(i=2;i<ARGC;i++){{n=split(ARGV[i],p,"{marker}");a=p[1];for(j=2;j<=n;j++)a=a ENVIRON["D"] p[j];n=split(a,p,q);a=p[1];for(j=2;j<=n;j++)a=a q "\\" q q p[j];c=c " " q a q}};print c}}' "$@")""#
    );
    let mut wrapped = vec!["-c".to_owned(), script, "sh".to_owned(), path.to_owned()];
    wrapped.push(std::mem::replace(command, "sh".to_owned()));
    wrapped.append(args);
    *args = wrapped;
}
