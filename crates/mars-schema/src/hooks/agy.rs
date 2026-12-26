//! `[hooks]` translated for Antigravity's `agy`, which reads `hooks.json` and runs shell
//! commands on its own events with its own payloads and replies.
//!
//! Mars writes, per hook, a data file (`hooks/mars-<name>.hooks.json`, beside the hook's
//! directory, which the file names in `dir`) holding the surviving Claude matcher groups as the
//! TypeScript targets' literal holds them and the Claude events each `agy` event serves, and
//! one `hooks.json` handler per `agy` event, which runs `mars hook run` on that file. The
//! runner (`src/hook_run`) turns `agy`'s payload into Claude's, applies
//! Claude's matcher, `if`, exit-code and answer rules, and answers in `agy`'s form. This
//! module is the rendering side; what the runner reads is [`DATA_VERSION`] of the file.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::portable::MatcherGroup;
use super::render::{self, Output, Rendered, Skip};
use super::targets::{self, Profile};
use super::typescript::{GroupRules, surviving_groups};
use super::{HOOK_DIR_TOKEN, Tokens};
use crate::harness::HarnessId;
use crate::tool_natives::{self, Native};

/// The data file's format version. Under Meridian the file's writer (the `mars` of whatever
/// venv ran the sync) and its reader (the `mars` bundled with the `meridian` on `PATH`) are
/// different installs, so the runner reads every version from 1 up to its own: a bump keeps
/// every older shape readable, and its release notes say to upgrade the `meridian` on `PATH`
/// before syncing with the new `mars`. A newer version is settled by the hook's failure rule.
pub const DATA_VERSION: u64 = 1;

/// The `--harness` the runner is invoked with.
pub const RUNNER_HARNESS: &str = "agy";

/// Claude events whose answer can block the action: only these honour `onFailure = "block"`.
/// The same set as `BLOCKING` in `typescript/core.ts`.
pub const BLOCKING: &[&str] = &["PreToolUse", "UserPromptSubmit", "Stop"];

/// One `agy` event and the Claude events it serves.
#[derive(Debug, PartialEq, Eq)]
struct Mapping {
    agy: &'static str,
    claude: &'static [&'static str],
}

/// How `agy` takes `[hooks]`: the event map, what has no `agy` event, and what an event
/// maps only approximately.
#[derive(Debug, PartialEq, Eq)]
pub struct Translation {
    events: &'static [Mapping],
    unsupported_events: &'static [(&'static str, &'static str)],
    /// Rendered Claude events whose answers or firing do not all carry over, with what.
    answer_limits: &'static [(&'static str, &'static str)],
}

pub(super) const AGY: Translation = Translation {
    events: &[
        Mapping {
            agy: "PreToolUse",
            claude: &["PreToolUse"],
        },
        Mapping {
            agy: "PostToolUse",
            claude: &["PostToolUse", "PostToolUseFailure"],
        },
        Mapping {
            agy: "SessionStart",
            claude: &["SessionStart"],
        },
        Mapping {
            agy: "Stop",
            claude: &["Stop"],
        },
        Mapping {
            agy: "PreInvocation",
            claude: &["UserPromptSubmit"],
        },
    ],
    unsupported_events: &[
        (
            "SessionEnd",
            "agy has no session-end event (its Stop fires at the end of each turn)",
        ),
        (
            "PermissionRequest",
            "agy has no permission hook: a PreToolUse `ask` answer is its only way to prompt",
        ),
    ],
    answer_limits: &[
        (
            "PreToolUse",
            "an `additionalContext` answer is dropped, and `updatedInput` replaces top-level keys only (a deleted key cannot be expressed)",
        ),
        (
            "PostToolUse",
            "agy passes no tool output and reads no answer from the hook: `block` and context answers are dropped",
        ),
        (
            "PostToolUseFailure",
            "agy passes no tool output and reads no answer from the hook: `block` and context answers are dropped",
        ),
        (
            "SessionStart",
            "agy fires it once per conversation and not on resume, so a `source` matcher only ever sees `startup`",
        ),
        (
            "UserPromptSubmit",
            "agy has no prompt event: the hook runs on its PreInvocation event when that is the first of a user prompt, which recurred at each prompt and only there in a probe",
        ),
    ],
};

impl Translation {
    fn maps(&self, claude_event: &str) -> bool {
        self.events.iter().any(|m| m.claude.contains(&claude_event))
    }

    /// The Claude events `agy`'s `agy_event` serves.
    pub fn serves(&self, agy_event: &str) -> &'static [&'static str] {
        self.events
            .iter()
            .find(|m| m.agy == agy_event)
            .map_or(&[], |m| m.claude)
    }
}

/// A Claude tool name, the canonical capability whose `agy` row in [`tool_natives`] holds the
/// current `agy` tools, and the `legacy` names older `agy` releases used. `Edit` takes
/// `write_file` too, as the `edit` capability does, but a payload's tool resolves to `Write`
/// first ([`claude_tool`]).
struct Tool {
    claude: &'static str,
    capability: &'static str,
    legacy: &'static [&'static str],
}

impl Tool {
    fn current(&self) -> &'static [&'static str] {
        tool_natives::lookup(self.capability, HarnessId::Agy).map_or(&[], Native::native_tools)
    }

    fn agy(&self) -> impl Iterator<Item = &'static str> {
        self.current().iter().chain(self.legacy).copied()
    }
}

/// Current `agy` names come from `tool_natives::AGY`; `legacy` holds the 1.5.x names it
/// replaced. Glob and Grep have no current name (`NoSwitch` in `tool_natives::AGY`): 1.6.4
/// finds and searches through its shell.
const TOOLS: &[Tool] = &[
    Tool {
        claude: "Bash",
        capability: "bash",
        legacy: &[],
    },
    Tool {
        claude: "Read",
        capability: "read",
        legacy: &["view_file"],
    },
    Tool {
        claude: "Write",
        capability: "write",
        legacy: &["write_to_file"],
    },
    Tool {
        claude: "Edit",
        capability: "edit",
        legacy: &[
            "replace_file_content",
            "multi_replace_file_content",
            "write_to_file",
        ],
    },
    Tool {
        claude: "Glob",
        capability: "glob",
        legacy: &["find_by_name"],
    },
    Tool {
        claude: "Grep",
        capability: "grep",
        legacy: &["grep_search"],
    },
    Tool {
        claude: "WebSearch",
        capability: "web_search",
        legacy: &[],
    },
];

/// Claude's tool input keys and the argument names `agy` uses, 1.6.4's (seen in live payloads)
/// first, then the 1.5.x names from its tool schemas. `edits` is a list of objects with keys of
/// their own from this table, as in Claude's `MultiEdit`.
const ARGS: &[(&str, &[&str])] = &[
    ("command", &["CommandLine"]),
    ("file_path", &["Path", "TargetFile", "AbsolutePath"]),
    ("content", &["Content", "CodeContent"]),
    ("old_string", &["Target", "TargetContent"]),
    ("new_string", &["Replacement", "ReplacementContent"]),
    ("edits", &["Edits", "ReplacementChunks"]),
];

/// The Claude tool name for one of `agy`'s tools; `None` for a tool Claude has no name for.
pub fn claude_tool(agy_tool: &str) -> Option<&'static str> {
    TOOLS
        .iter()
        .find(|tool| tool.agy().any(|name| name == agy_tool))
        .map(|tool| tool.claude)
}

/// The `agy` tools a Claude tool name stands for, in every release a hook may meet.
fn agy_tools(claude_tool: &str) -> Vec<&'static str> {
    TOOLS
        .iter()
        .find(|tool| tool.claude == claude_tool)
        .map_or_else(Vec::new, |tool| tool.agy().collect())
}

/// The Claude input key for an `agy` argument name.
pub fn claude_arg(agy_arg: &str) -> Option<&'static str> {
    ARGS.iter()
        .find(|(_, agy)| agy.contains(&agy_arg))
        .map(|(claude, _)| *claude)
}

/// The `agy` argument names a Claude input key goes by, most likely first.
pub fn agy_args(claude_arg: &str) -> &'static [&'static str] {
    ARGS.iter()
        .find(|(claude, _)| *claude == claude_arg)
        .map_or(&[], |(_, agy)| agy)
}

/// Claude's matcher as a list of plain names (`A|B`, `A,B`), or `None` when it is a regular
/// expression. The runner (`src/hook_run`) matches by the same rule.
pub fn plain_names(pattern: &str) -> Option<Vec<&str>> {
    (!pattern.is_empty()
        && pattern
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ' ' | ',' | '|' | '-')))
    .then(|| pattern.split(['|', ',']).map(str::trim).collect::<Vec<_>>())
}

/// Why the runner could not evaluate a Claude matcher: it compiles anything but a plain
/// name list as a Rust `regex`, which Claude's JavaScript regex is not.
fn matcher_problem(pattern: &str) -> Option<String> {
    if pattern.is_empty() || pattern == "*" || plain_names(pattern).is_some() {
        return None;
    }
    render::regex_problem(pattern)
        .err()
        .map(|reason| format!("`mars hook run` cannot compile matcher `{pattern}`: {reason}"))
}

/// The `agy` matcher for a tool event: the `agy` names of every Claude tool the groups
/// match when all of them match plain names, else `*` (the runner applies Claude's matcher
/// either way).
fn agy_matcher(claude_events: &[(&str, Vec<Value>)]) -> String {
    let mut names = Vec::new();
    for (_, groups) in claude_events {
        for group in groups {
            let Some(pattern) = group["matcher"]
                .as_str()
                .filter(|m| !m.is_empty() && *m != "*")
            else {
                return "*".into();
            };
            let Some(plain) = plain_names(pattern) else {
                return "*".into();
            };
            for name in plain {
                let tools = agy_tools(name);
                if tools.is_empty() {
                    return "*".into();
                }
                names.extend(tools);
            }
        }
    }
    names.sort_unstable();
    names.dedup();
    names.join("|")
}

/// The tools the groups' plain-name matchers name that only older `agy` releases have, so the
/// matcher never fires on the verified one.
fn retired_tools(groups: &[Value]) -> Vec<&'static Tool> {
    let named: Vec<&str> = groups
        .iter()
        .filter_map(|group| group["matcher"].as_str().and_then(plain_names))
        .flatten()
        .collect();
    TOOLS
        .iter()
        .filter(|tool| tool.current().is_empty() && named.contains(&tool.claude))
        .collect()
}

/// The seconds `agy` waits for the runner: the runner runs a group's handlers in sequence,
/// each up to its own timeout (an `async` handler none), and `agy` must outlast the last
/// kill so the runner can answer.
fn runner_timeout(claude_events: &[(&str, Vec<Value>)]) -> u64 {
    let total: f64 = claude_events
        .iter()
        .flat_map(|(_, groups)| groups)
        .flat_map(|group| group["handlers"].as_array().into_iter().flatten())
        .filter_map(|handler| handler["timeout"].as_f64())
        .sum();
    total.ceil() as u64 + 1
}

/// Whether a handler of the served events asks to block when the hook itself fails.
fn blocks_on_failure(claude_events: &[(&str, Vec<Value>)]) -> bool {
    claude_events
        .iter()
        .filter(|(event, _)| BLOCKING.contains(event))
        .flat_map(|(_, groups)| groups)
        .flat_map(|group| group["handlers"].as_array().into_iter().flatten())
        .any(|handler| handler["onFailure"] == "block")
}

/// The command `agy` runs for one event: `mars` run by `command` (its program, then the words
/// before `mars`'s own arguments), behind a guard that settles a missing program by the
/// hook's failure rule (exit 1 blocks the call, exit 0 with no output leaves it alone).
/// Without the guard a missing program exits 127, which `agy` reads as a block. `data` is
/// relative to `.agy/`, where `agy` runs it.
pub fn runner_command(
    command: &[String],
    agy_event: &str,
    data: &str,
    block: bool,
    windows: bool,
) -> String {
    let (program, prefix) = command
        .split_first()
        .map_or(("", &[][..]), |(p, r)| (p.as_str(), r));
    let on_failure = if block { "block" } else { "continue" };
    let args = format!(
        "hook run --harness {RUNNER_HARNESS} --event {agy_event} --on-failure {on_failure}"
    );
    if windows {
        // `agy` runs `cmd /c` there. Untested: no Windows machine has run it.
        let data = data.replace('/', "\\");
        let prefix: String = prefix.iter().map(|word| format!(" \"{word}\"")).collect();
        // `if exist` finds a path, `where` a name on `PATH`.
        let found = if program.contains(['\\', '/']) {
            format!("if exist \"{program}\"")
        } else {
            format!("where /q \"{program}\" & if not errorlevel 1")
        };
        format!(
            "{found} (\"{program}\"{prefix} {args} \"{data}\") else (exit /b {})",
            u8::from(block)
        )
    } else {
        let quote = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
        let prefix: String = prefix
            .iter()
            .map(|word| format!(" {}", quote(word)))
            .collect();
        // As on Windows, a path is tested as a file and a name looked up on `PATH`: dash's
        // `command -v` accepts any existing path, and `-x` a directory.
        let found = if program.contains('/') {
            "[ -f \"$m\" ] && [ -x \"$m\" ]"
        } else {
            "command -v \"$m\" >/dev/null"
        };
        format!(
            "m={}; {found} || {{ echo \"mars hook: $m not found; run mars sync\" >&2; exit {}; }}; exec \"$m\"{prefix} {args} {}",
            quote(program),
            u8::from(block),
            quote(data)
        )
    }
}

/// `table` (the events Claude knows) translated for `agy`, with `tokens` substituted.
/// `${MARS_HOOK_DIR}` stays in the data file: the runner resolves it from the file's `dir`
/// (the hook's directory relative to `.agy/`), so the file holds no machine path.
pub(super) fn render(
    table: &[(&str, &[MatcherGroup])],
    profile: &Profile,
    translation: &Translation,
    tokens: &Tokens<'_>,
    windows: bool,
) -> Rendered {
    let mut skips = Vec::new();
    let mut answer_limits = Vec::new();
    let mut skip = |event: &str, reason: String| {
        skips.push(Skip {
            event: Some(event.to_owned()),
            reason,
        })
    };
    let deferred = Tokens {
        hook_dir: HOOK_DIR_TOKEN,
        ..*tokens
    };
    for &(event, _) in table {
        if !translation.maps(event) {
            let reason = translation
                .unsupported_events
                .iter()
                .find(|(name, _)| *name == event)
                .map_or_else(
                    || format!("{} has no such event", HarnessId::Agy.display_name()),
                    |(_, reason)| (*reason).to_owned(),
                );
            skip(event, reason);
        }
    }
    let mut entries = BTreeMap::new();
    let mut serves = serde_json::Map::new();
    let mut by_claude = serde_json::Map::new();
    for mapping in translation.events {
        let row = profile
            .event(mapping.agy)
            .expect("every mapped agy event has a row");
        let mut kept: Vec<(&str, Vec<Value>)> = Vec::new();
        for &claude_name in mapping.claude {
            let Some((_, groups)) = table.iter().find(|(event, _)| *event == claude_name) else {
                continue;
            };
            let claude = targets::claude_event(claude_name).expect("Claude's event");
            let groups = surviving_groups(
                claude_name,
                groups,
                claude,
                &GroupRules {
                    harness_name: HarnessId::Agy.display_name(),
                    supplies_matcher: row.matcher.is_some(),
                    tokens: &deferred,
                    matcher_problem: &matcher_problem,
                },
                &mut skip,
            );
            if groups.is_empty() {
                continue;
            }
            if let Some((_, limit)) = translation
                .answer_limits
                .iter()
                .find(|(name, _)| *name == claude_name)
            {
                answer_limits.push(Skip {
                    event: Some(claude_name.to_owned()),
                    reason: (*limit).to_owned(),
                });
            }
            if row.is_tool_event() {
                for tool in retired_tools(&groups) {
                    answer_limits.push(Skip {
                        event: Some(claude_name.to_owned()),
                        reason: format!(
                            "{} has no `{}` tool (it searches through `run_command`), so the `{}` matcher fires only on older agy releases, as `{}`",
                            profile.verified_against.unwrap_or("agy"),
                            tool.claude,
                            tool.claude,
                            tool.legacy.join("|"),
                        ),
                    });
                }
            }
            kept.push((claude_name, groups));
        }
        if kept.is_empty() {
            continue;
        }
        let command = runner_command(
            tokens.mars_command,
            mapping.agy,
            tokens.generated_file,
            blocks_on_failure(&kept),
            windows,
        );
        let handler = json!({
            "type": "command",
            "command": command,
            "timeout": runner_timeout(&kept),
        });
        let entry = if row.is_tool_event() {
            json!({"matcher": agy_matcher(&kept), "hooks": [handler]})
        } else {
            handler
        };
        entries.insert(
            mapping.agy.to_owned(),
            vec![serde_json::from_value(entry).expect("a JSON value is an ordered value")],
        );
        serves.insert(
            mapping.agy.to_owned(),
            kept.iter().map(|(event, _)| *event).collect(),
        );
        for (claude_name, groups) in kept {
            by_claude.insert(claude_name.to_owned(), Value::Array(groups));
        }
    }
    let data_file = (!entries.is_empty()).then(|| {
        let data = json!({
            "version": DATA_VERSION,
            "name": tokens.hook_name,
            "dir": tokens.hook_dir,
            "verified": profile.verified_against,
            "serves": serves,
            "events": by_claude,
        });
        serde_json::to_string_pretty(&data).expect("a JSON value serializes") + "\n"
    });
    Rendered {
        output: Output::Keyed {
            events: entries,
            data_file,
        },
        skips,
        answer_limits,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HarnessId;
    use crate::tool_natives::lookup;

    /// Every hook tool row names a canonical capability in `tool_natives` whose Claude row
    /// includes its `claude` name, so `current()` always tracks `tool_natives::AGY`.
    #[test]
    fn every_hook_tool_matches_the_native_tool_table() {
        for tool in TOOLS {
            assert!(
                lookup(tool.capability, HarnessId::Agy).is_some(),
                "{}: `{}` has no agy row in tool_natives",
                tool.claude,
                tool.capability
            );
            let claude =
                lookup(tool.capability, HarnessId::Claude).expect("Claude row for capability");
            assert!(
                claude.native_tools().contains(&tool.claude),
                "{}: not in Claude's `{}` row",
                tool.claude,
                tool.capability
            );
        }
    }

    /// A matcher naming a tool `agy` 1.6.4 lacks keeps its 1.5.x name and says it never fires
    /// on 1.6.4.
    #[test]
    fn a_matcher_for_a_retired_tool_warns() {
        let (hooks, _) = super::super::portable::PortableHooks::from_claude_json(
            r#"{"PreToolUse":[{"matcher":"Grep|Glob","hooks":[{"type":"command","command":"x"}]}]}"#,
        )
        .unwrap();
        let profile = targets::target(".agy").unwrap().profile;
        let rendered = hooks.render(&profile, &Tokens::default());
        let Output::Keyed { events, .. } = &rendered.output else {
            panic!("agy renders keyed output");
        };
        assert_eq!(
            events["PreToolUse"][0].to_json()["matcher"],
            "find_by_name|grep_search"
        );
        let retired: Vec<_> = rendered
            .answer_limits
            .iter()
            .filter(|limit| limit.reason.contains("run_command"))
            .map(|limit| (limit.event.as_deref(), limit.reason.as_str()))
            .collect();
        assert_eq!(
            retired,
            [
                (
                    Some("PreToolUse"),
                    "agy 1.6.4 has no `Glob` tool (it searches through `run_command`), so the `Glob` matcher fires only on older agy releases, as `find_by_name`"
                ),
                (
                    Some("PreToolUse"),
                    "agy 1.6.4 has no `Grep` tool (it searches through `run_command`), so the `Grep` matcher fires only on older agy releases, as `grep_search`"
                ),
            ]
        );
    }

    /// A file tool shared by two Claude tools resolves to `Write`, in either release, and a
    /// Claude matcher covers both releases' names.
    #[test]
    fn file_tools_resolve_across_agy_releases() {
        for (agy, claude) in [
            ("write_file", "Write"),
            ("write_to_file", "Write"),
            ("edit_file", "Edit"),
            ("replace_file_content", "Edit"),
            ("read_file", "Read"),
            ("view_file", "Read"),
        ] {
            assert_eq!(claude_tool(agy), Some(claude), "{agy}");
        }
        assert_eq!(agy_tools("Write"), ["write_file", "write_to_file"]);
        assert_eq!(agy_tools("Read"), ["read_file", "view_file"]);
    }
}
