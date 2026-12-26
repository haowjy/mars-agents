//! `mars hook run`: the command a translated hook's `hooks.json` entry runs
//! (`mars_schema::hooks::agy`). It reads `agy`'s payload on stdin, builds Claude's,
//! runs the hook's matching commands with Claude's rules (`logic`) and answers in the form
//! `agy` reads for that event. Hidden: only a `hooks.json` Mars wrote names it.
//!
//! Past the data file and stdin it always exits 0 with a reply valid for the event, because
//! `agy` blocks a call on any other exit, and on a reply carrying another event's field.
//! A hook that cannot run at all (data file unreadable, or of a version newer than this `mars` reads) is settled by
//! `--on-failure`, as the entry's guard settles a missing binary: `block` exits 1, `continue`
//! exits 0 with empty stdout.

mod exec;
mod logic;

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand, ValueEnum};
use mars_schema::hooks::HOOK_DIR_TOKEN;
use mars_schema::hooks::agy::{DATA_VERSION, RUNNER_HARNESS, agy_args, claude_arg, claude_tool};
use serde_json::{Map, Value, json};

use crate::types::{managed_cmd, meridian_managed_from_env};

use logic::{Data, Handler, Moment, Outcome, Permission, fire};

#[derive(Debug, Args)]
pub struct HookArgs {
    #[command(subcommand)]
    pub command: HookCommand,
}

#[derive(Debug, Subcommand)]
pub enum HookCommand {
    /// Run a translated hook for one harness event (read by `agy`, not run by hand).
    Run(RunArgs),
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum OnFailure {
    Block,
    Continue,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// The harness whose payload arrives on stdin.
    #[arg(long)]
    harness: String,
    /// The harness's event.
    #[arg(long)]
    event: String,
    /// What a hook that cannot run at all does.
    #[arg(long, value_enum)]
    on_failure: OnFailure,
    /// The hook's data file, `hooks/mars-<name>.hooks.json`.
    data: PathBuf,
}

pub fn run(args: &HookArgs) -> i32 {
    let HookCommand::Run(args) = &args.command;
    match answer(args) {
        Ok(reply) => {
            if let Some(reply) = reply {
                println!("{reply}");
            }
            0
        }
        Err(message) => {
            eprintln!("mars hook run: {message}");
            match args.on_failure {
                OnFailure::Block => 1,
                OnFailure::Continue => 0,
            }
        }
    }
}

fn answer(args: &RunArgs) -> Result<Option<String>, String> {
    if args.harness != RUNNER_HARNESS {
        return Err(format!("no translation for harness `{}`", args.harness));
    }
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    let path = cwd.join(&args.data);
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("{} is not JSON: {error}", path.display()))?;
    let version = value.get("version").and_then(Value::as_u64);
    match version {
        Some(1..=DATA_VERSION) => {}
        Some(newer) if newer > DATA_VERSION => {
            return Err(format!(
                "{} has format version {newer}, newer than this mars reads ({DATA_VERSION}); {}",
                path.display(),
                if meridian_managed_from_env() {
                    "upgrade the `meridian` on PATH"
                } else {
                    "upgrade mars, or run `mars sync` with the mars that is installed"
                }
            ));
        }
        _ => {
            return Err(format!(
                "{} has no format version this mars reads; run `{}`",
                path.display(),
                managed_cmd("mars sync")
            ));
        }
    }
    let mut data: Data = serde_json::from_value(value)
        .map_err(|error| format!("{} is not a hook: {error}", path.display()))?;
    // `agy` runs the command from `.agy/`, which `data.dir` is relative to.
    let hook_dir = cwd.join(&data.dir).to_string_lossy().into_owned();
    for group in data.events.values_mut().flatten() {
        for handler in &mut group.handlers {
            expand_hook_dir(handler, &hook_dir);
        }
    }
    let mut stdin = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut stdin)
        .map_err(|error| format!("cannot read stdin: {error}"))?;
    let payload: Value = serde_json::from_str(&stdin)
        .map_err(|error| format!("stdin is not the harness's JSON: {error}"))?;
    Ok(translate(&data, &args.event, &payload))
}

fn expand_hook_dir(handler: &mut Handler, hook_dir: &str) {
    let expand = |text: &mut String| *text = text.replace(HOOK_DIR_TOKEN, hook_dir);
    expand(&mut handler.command);
    handler.command_windows.iter_mut().for_each(expand);
    handler.condition.iter_mut().for_each(expand);
}

/// `agy`'s payload for `agy_event` run through the hook, and the reply `agy` reads; `None`
/// is empty stdout.
fn translate(data: &Data, agy_event: &str, payload: &Value) -> Option<String> {
    let str_of = |key: &str| payload.get(key).and_then(Value::as_str).unwrap_or_default();
    let cwd = match str_of("cwd") {
        "" => std::env::current_dir().unwrap_or_default(),
        cwd => PathBuf::from(cwd),
    };
    let served = data
        .serves
        .get(agy_event)
        .map(Vec::as_slice)
        .unwrap_or_default();

    let claude_event = match agy_event {
        // `agy` passes no tool output: its `error` field is what tells a failure.
        "PostToolUse" => {
            let wanted = if str_of("error").is_empty() {
                "PostToolUse"
            } else {
                "PostToolUseFailure"
            };
            served.iter().find(|event| *event == wanted)
        }
        // `agy` fires PreInvocation before every model call: the first of a prompt is 0.
        "PreInvocation" if payload.get("invocationNum").and_then(Value::as_u64) != Some(0) => None,
        _ => served.first(),
    };
    let Some(claude_event) = claude_event else {
        return reply(agy_event, &Outcome::default(), None);
    };

    let empty_args = Map::new();
    let call = payload.get("toolCall").unwrap_or(&Value::Null);
    let tool_call = matches!(agy_event, "PreToolUse" | "PostToolUse").then(|| {
        let args = call
            .get("args")
            .and_then(Value::as_object)
            .unwrap_or(&empty_args);
        let name = call.get("name").and_then(Value::as_str).unwrap_or_default();
        ToolCall::from_agy(name, args, &cwd)
    });

    let mut fields = Map::new();
    let mut matcher = None;
    let mut tool_ref = None;
    match agy_event {
        "PreToolUse" | "PostToolUse" => {
            let tc = tool_call.as_ref().expect("tool event builds tool_call");
            fields.insert("tool_name".into(), tc.tool.clone().into());
            fields.insert("tool_input".into(), tc.input.clone());
            fields.insert(
                "tool_use_id".into(),
                call.get("id").cloned().unwrap_or_default(),
            );
            if claude_event == "PostToolUseFailure" {
                fields.insert("error".into(), str_of("error").into());
            }
            matcher = Some(tc.tool.as_str());
            tool_ref = Some((tc.tool.as_str(), &tc.input));
        }
        // `agy` fires SessionStart once per conversation and not on resume.
        "SessionStart" => {
            fields.insert("source".into(), "startup".into());
            matcher = Some("startup");
        }
        "PreInvocation" => {
            fields.insert("prompt".into(), str_of("lastUserInput").into());
        }
        "Stop" => {
            // `continuationActive` is false on every Stop, even after a `continue`; the Stop
            // hooks of one turn are counted from 0 by `executionNum`.
            let active = payload
                .get("executionNum")
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 0);
            fields.insert("stop_hook_active".into(), active.into());
        }
        _ => {}
    }
    let mut stdin = Map::new();
    stdin.insert("session_id".into(), str_of("conversationId").into());
    stdin.insert("transcript_path".into(), str_of("transcriptPath").into());
    stdin.insert("cwd".into(), cwd.to_string_lossy().into());
    stdin.insert("hook_event_name".into(), claude_event.as_str().into());
    stdin.extend(fields);
    let stdin = Value::Object(stdin).to_string();
    let moment = Moment {
        cwd: &cwd,
        matcher,
        tool: tool_ref,
        stdin: &stdin,
    };
    let outcome = fire(data, claude_event, &moment, &mut |handler| {
        exec::run(handler, moment.stdin, moment.cwd)
    });
    reply(agy_event, &outcome, tool_call.as_ref())
}

/// An `agy` tool call as Claude hooks see it, plus the translation state needed to turn
/// `updatedInput` back into an `agy` `overwrite`.
struct ToolCall<'a> {
    tool: String,
    input: Value,
    /// `Some` only when `agy`'s tool had a Claude counterpart and its arguments were translated.
    translated: Option<TranslatedArgs<'a>>,
}

struct TranslatedArgs<'a> {
    original: &'a Map<String, Value>,
    /// Keys synthesized into `input` from `edits` (not present in `original`).
    synthesized: Vec<&'static str>,
}

impl<'a> ToolCall<'a> {
    /// Claude's tool name and input for one `agy` tool call; a tool Claude has no name for
    /// keeps its own name and arguments.
    fn from_agy(name: &str, args: &'a Map<String, Value>, cwd: &Path) -> Self {
        let Some(tool) = claude_tool(name) else {
            return Self {
                tool: name.to_owned(),
                input: Value::Object(args.clone()),
                translated: None,
            };
        };
        let mut input = claude_keys(args);
        let mut synthesized = Vec::new();
        if let Some(Value::Array(edits)) = input.get_mut("edits") {
            for edit in edits.iter_mut() {
                if let Value::Object(item) = edit {
                    *item = claude_keys(item);
                }
            }
            // An `Edit` guard reads `old_string` and `new_string`: a call making several edits
            // shows it every hunk, one per line.
            let joined: Vec<(&'static str, String)> = ["old_string", "new_string"]
                .into_iter()
                .filter_map(|key| {
                    let parts: Vec<&str> = edits.iter().filter_map(|e| e[key].as_str()).collect();
                    (!parts.is_empty()).then(|| (key, parts.join("\n")))
                })
                .collect();
            for (key, text) in joined {
                if !input.contains_key(key) {
                    input.insert(key.into(), text.into());
                    synthesized.push(key);
                }
            }
        }
        if let Some(path) = input.get("file_path").and_then(Value::as_str)
            && Path::new(path).is_relative()
        {
            let absolute = cwd.join(path).to_string_lossy().into_owned();
            input.insert("file_path".into(), absolute.into());
        }
        Self {
            tool: tool.to_owned(),
            input: Value::Object(input),
            translated: Some(TranslatedArgs {
                original: args,
                synthesized,
            }),
        }
    }

    /// `updatedInput` as an `agy` overwrite: the keys the hook changed from what it was sent,
    /// in `agy`'s argument names (verbatim for an untranslated tool). `Err` when the change
    /// cannot be expressed: `agy` takes either `Edits` or `Target` and `Replacement`, and the
    /// synthesized `old_string` and `new_string` of a multi-edit call have no place to go
    /// unless `edits` itself changed. The call is denied then rather than run unchanged.
    fn overwrite(&self, updated: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let sent = self.input.as_object().expect("tool_input is an object");
        let changed = |key: &str| {
            updated
                .get(key)
                .is_some_and(|value| sent.get(key) != Some(value))
        };
        let Some(translated) = &self.translated else {
            return Ok(updated
                .iter()
                .filter(|(key, _)| changed(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect());
        };
        let mut overwrite = Map::new();
        for (key, value) in updated {
            if !changed(key) {
                continue;
            }
            if translated.synthesized.contains(&key.as_str()) {
                if changed("edits") {
                    continue;
                }
                return Err(format!(
                    "the hook changed `{key}` of a call making several edits; rewrite `edits` instead"
                ));
            }
            let (name, original_value) = agy_name(key, translated.original);
            let value = match (key.as_str(), value, original_value) {
                ("edits", Value::Array(edits), Some(Value::Array(before))) => {
                    agy_edits(edits, before).into()
                }
                _ => value.clone(),
            };
            overwrite.insert(name.to_owned(), value);
        }
        Ok(overwrite)
    }
}

/// `args` with each `agy` argument name replaced by Claude's input key.
fn claude_keys(args: &Map<String, Value>) -> Map<String, Value> {
    args.iter()
        .map(|(key, value)| (claude_arg(key).unwrap_or(key).to_owned(), value.clone()))
        .collect()
}

/// Claude's `edits` items in the argument names `before` (the call's own items) used.
fn agy_edits(edits: &[Value], before: &[Value]) -> Vec<Value> {
    let used: Map<String, Value> = before
        .iter()
        .filter_map(Value::as_object)
        .flatten()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    edits
        .iter()
        .map(|edit| match edit {
            Value::Object(item) => item
                .iter()
                .map(|(key, value)| (agy_name(key, &used).0.to_owned(), value.clone()))
                .collect::<Map<_, _>>()
                .into(),
            other => other.clone(),
        })
        .collect()
}

/// The `agy` name for a translated tool's `key`: the one `original` used, else the first `agy`
/// has been seen to take (or `key` itself when unmapped); and `original`'s value under it.
fn agy_name<'a>(key: &'a str, original: &'a Map<String, Value>) -> (&'a str, Option<&'a Value>) {
    let names = agy_args(key);
    if names.is_empty() {
        return (key, original.get(key));
    }
    names
        .iter()
        .copied()
        .find_map(|name| original.get(name).map(|value| (name, Some(value))))
        .unwrap_or((names[0], None))
}

/// The reply `agy` reads on `agy_event`; `None` is empty stdout, `PreToolUse`'s "no opinion"
/// (`{}` there is a block).
fn reply(agy_event: &str, outcome: &Outcome, call: Option<&ToolCall<'_>>) -> Option<String> {
    let system_message = |text: &str| json!({"systemMessage": {"systemMessage": text}});
    let reply = match agy_event {
        "PreToolUse" => match (&outcome.block, outcome.permission) {
            (Some(reason), _) => json!({"decision": "deny", "reason": reason}),
            (None, Some(permission)) => {
                let decision = match permission {
                    Permission::Ask => "ask",
                    Permission::Allow => "allow",
                };
                let mut reply = json!({"decision": decision});
                if let (Some(updated), Some(call)) = (&outcome.updated_input, call) {
                    match call.overwrite(updated) {
                        Ok(overwrite) if overwrite.is_empty() => {}
                        Ok(overwrite) => reply["overwrite"] = overwrite.into(),
                        Err(reason) => reply = json!({"decision": "deny", "reason": reason}),
                    }
                }
                reply
            }
            (None, None) => return None,
        },
        "Stop" => match &outcome.block {
            Some(reason) => json!({"decision": "continue", "reason": reason}),
            None => json!({}),
        },
        "SessionStart" | "PreInvocation" => match (&outcome.block, &outcome.context) {
            (Some(message), _) => json!({
                "injectSteps": [{"errorMessage": {"userMessage": message}}],
                "terminationBehavior": "terminate",
            }),
            (None, Some(context)) => json!({"injectSteps": [system_message(context)]}),
            (None, None) => json!({}),
        },
        _ => json!({}),
    };
    Some(reply.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(block: Option<&str>, context: Option<&str>) -> Outcome {
        Outcome {
            block: block.map(str::to_owned),
            context: context.map(str::to_owned),
            ..Outcome::default()
        }
    }

    fn permitted(permission: Permission, updated: Option<Value>) -> Outcome {
        Outcome {
            permission: Some(permission),
            updated_input: updated.and_then(|v| v.as_object().cloned()),
            ..Outcome::default()
        }
    }

    /// `agy` 1.6.4's file tools and arguments reach the hook as Claude's, and an
    /// `updatedInput` goes back in the names the call used.
    #[test]
    fn agy_file_calls_translate_both_ways() {
        let cwd = if cfg!(windows) {
            Path::new(r"C:\w")
        } else {
            Path::new("/w")
        };
        let abs = cwd.join("a").to_string_lossy().into_owned();
        let joined = cwd.join("a.txt").to_string_lossy().into_owned();
        for (agy, args, claude, input) in [
            (
                "write_file",
                json!({"Path": "a.txt", "Content": "x"}),
                "Write",
                json!({"file_path": joined, "content": "x"}),
            ),
            (
                "edit_file",
                json!({"Path": abs, "Target": "x", "Replacement": "y"}),
                "Edit",
                json!({"file_path": abs, "old_string": "x", "new_string": "y"}),
            ),
            (
                "read_file",
                json!({"Path": abs}),
                "Read",
                json!({"file_path": abs}),
            ),
            (
                "replace_file_content",
                json!({"TargetFile": abs, "TargetContent": "x"}),
                "Edit",
                json!({"file_path": abs, "old_string": "x"}),
            ),
        ] {
            let args = args.as_object().unwrap();
            let call = ToolCall::from_agy(agy, args, cwd);
            assert_eq!((call.tool, call.input), (claude.to_owned(), input), "{agy}");
        }
        let obj = |v: Value| v.as_object().unwrap().clone();
        let overwrite = |updated: Value, original: Value| {
            let original = obj(original);
            ToolCall::from_agy("edit_file", &original, cwd)
                .overwrite(&obj(updated))
                .map(Value::Object)
        };
        assert_eq!(
            overwrite(json!({"new_string": "z"}), json!({})),
            Ok(json!({"Replacement": "z"}))
        );
        assert_eq!(
            overwrite(
                json!({"new_string": "z"}),
                json!({"ReplacementContent": "y"})
            ),
            Ok(json!({"ReplacementContent": "z"}))
        );

        // A call making several edits shows a guard every hunk, and a rewrite of its edits
        // goes back as `Edits` alone: `agy` rejects `Edits` beside `Target` or `Replacement`.
        let multi = json!({"Path": abs, "Edits": [
            {"Target": "a", "Replacement": "b"},
            {"Target": "c", "Replacement": "d", "AllowMultiple": true},
        ]});
        let call = ToolCall::from_agy("edit_file", multi.as_object().unwrap(), cwd);
        let sent = call.input.clone();
        assert_eq!(
            sent,
            json!({"file_path": abs, "old_string": "a\nc", "new_string": "b\nd", "edits": [
                {"old_string": "a", "new_string": "b"},
                {"old_string": "c", "new_string": "d", "AllowMultiple": true},
            ]})
        );
        let mut rewritten = sent.clone();
        rewritten["edits"][1]["new_string"] = "D".into();
        assert_eq!(
            overwrite(rewritten, multi.clone()),
            Ok(json!({"Edits": [
                {"Target": "a", "Replacement": "b"},
                {"Target": "c", "Replacement": "D", "AllowMultiple": true},
            ]}))
        );
        let mut joined = sent.clone();
        joined["new_string"] = "b\nD".into();
        assert!(overwrite(joined, multi.clone()).is_err());
        assert_eq!(overwrite(sent, multi), Ok(json!({})));

        // An MCP tool's arguments are not translated, so a rewrite keeps their names—including
        // newly added keys and nested array items whose names collide with Claude input keys.
        let mcp = json!({"edits": [{"new_string": "y"}], "items": [{"a": 1}], "new_string": "z"});
        let rewritten = json!({
            "content": "added",
            "edits": [{"new_string": "Y"}],
            "items": [{"a": 1, "command": "ls"}],
            "new_string": "Z",
        });
        let call = ToolCall::from_agy("mcp_notes_save", mcp.as_object().unwrap(), cwd);
        assert_eq!(call.input, mcp);
        assert_eq!(
            call.overwrite(&obj(rewritten.clone())).map(Value::Object),
            Ok(rewritten)
        );
    }

    /// One stray field on a reply blocks a tool or is read as another event's answer, so
    /// each event's reply is pinned whole.
    #[test]
    fn replies_carry_only_what_agy_reads_on_the_event() {
        let args = json!({"CommandLine": "ls", "Path": "/a"});
        let call = ToolCall::from_agy("run_command", args.as_object().unwrap(), Path::new("/"));
        let cases: Vec<(&str, Outcome, Option<Value>)> = vec![
            ("PreToolUse", Outcome::default(), None),
            (
                "PreToolUse",
                outcome(Some("no"), Some("ctx")),
                Some(json!({"decision": "deny", "reason": "no"})),
            ),
            ("PreToolUse", outcome(None, Some("ctx")), None),
            (
                "PreToolUse",
                permitted(Permission::Ask, None),
                Some(json!({"decision": "ask"})),
            ),
            (
                "PreToolUse",
                permitted(
                    Permission::Allow,
                    Some(json!({"command": "ls -l", "file_path": "/b"})),
                ),
                Some(
                    json!({"decision": "allow", "overwrite": {"CommandLine": "ls -l", "Path": "/b"}}),
                ),
            ),
            (
                "PostToolUse",
                outcome(Some("no"), Some("ctx")),
                Some(json!({})),
            ),
            ("Stop", Outcome::default(), Some(json!({}))),
            (
                "Stop",
                outcome(Some("again"), None),
                Some(json!({"decision": "continue", "reason": "again"})),
            ),
            ("SessionStart", Outcome::default(), Some(json!({}))),
            (
                "SessionStart",
                outcome(None, Some("ctx")),
                Some(json!({"injectSteps": [{"systemMessage": {"systemMessage": "ctx"}}]})),
            ),
            (
                "PreInvocation",
                outcome(Some("no"), Some("ctx")),
                Some(json!({
                    "injectSteps": [{"errorMessage": {"userMessage": "no"}}],
                    "terminationBehavior": "terminate",
                })),
            ),
            ("PreInvocation", Outcome::default(), Some(json!({}))),
        ];
        for (event, outcome, expected) in cases {
            let got = reply(event, &outcome, Some(&call))
                .map(|text| serde_json::from_str::<Value>(&text).unwrap());
            assert_eq!(got, expected, "{event} {outcome:?}");
        }
    }
}
