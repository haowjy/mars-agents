//! Shared output formatting for CLI commands.
//!
//! Supports two modes: human-readable tables and JSON.
//! Colors only a terminal, and never when `NO_COLOR` is set.

use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use termcolor::{Color, ColorChoice, ColorSpec, StandardStream, WriteColor};

use crate::diagnostic::Diagnostic;
use crate::sync::SyncReport;
use crate::sync::apply::{ActionOutcome, ActionTaken};
use crate::types::managed_cmd;

/// One row of the `mars agents` / `mars skills` list table.
pub struct CatalogRow<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub model_invocable: bool,
    pub scope: &'a str,
    /// What the item runs on; `None` leaves the column out.
    pub runs_on: Option<&'a str>,
    pub description: &'a str,
}

/// Print the `NAME <kind> M-INV SCOPE DESCRIPTION` table shared by `mars agents` and
/// `mars skills`; `kind_header` is `MODE` or `TYPE`.
pub fn print_catalog_table(rows: &[CatalogRow<'_>], kind_header: &str, empty: &str) {
    if rows.is_empty() {
        println!("  {empty}");
        return;
    }
    let width = |header: &str, f: fn(&CatalogRow<'_>) -> usize| {
        rows.iter().map(f).max().unwrap_or(0).max(header.len())
    };
    let name_w = width("NAME", |r| r.name.len());
    let kind_w = width(kind_header, |r| r.kind.len());
    let scope_w = width("SCOPE", |r| r.scope.len());
    let runs_w = rows
        .iter()
        .filter_map(|r| r.runs_on.map(|text| text.chars().count()))
        .max();
    let runs_header = runs_w.map_or(String::new(), |w| {
        format!("{:<w$}  ", "RUNS ON", w = w.max(7))
    });
    println!(
        "{:<name_w$}  {:<kind_w$}  {:<5}  {:<scope_w$}  {runs_header}DESCRIPTION",
        "NAME", kind_header, "M-INV", "SCOPE"
    );
    for r in rows {
        let inv = if r.model_invocable { "yes" } else { "no" };
        let runs = runs_w.map_or(String::new(), |w| {
            let text = r.runs_on.unwrap_or("");
            let pad = w.max(7).saturating_sub(text.chars().count());
            format!("{text}{}  ", " ".repeat(pad))
        });
        println!(
            "{:<name_w$}  {:<kind_w$}  {:<5}  {:<scope_w$}  {runs}{}",
            r.name, r.kind, inv, r.scope, r.description
        );
    }
}

/// Color only a terminal: `ColorChoice::Auto` checks `TERM` and `NO_COLOR` but not whether the
/// stream is a terminal, so piped output carried raw escape codes.
///
/// Respects `NO_COLOR` env var (https://no-color.org/).
fn color_choice(is_terminal: bool) -> ColorChoice {
    if is_terminal && std::env::var_os("NO_COLOR").is_none() {
        ColorChoice::Auto
    } else {
        ColorChoice::Never
    }
}

fn stdout_stream() -> StandardStream {
    StandardStream::stdout(color_choice(std::io::stdout().is_terminal()))
}

fn stderr_stream() -> StandardStream {
    StandardStream::stderr(color_choice(std::io::stderr().is_terminal()))
}

/// Entry in the list command output.
#[derive(Debug, Serialize)]
pub struct ListEntry {
    pub source: String,
    pub item: String,
    pub kind: String,
    pub version: String,
    pub status: String,
}

/// Catalog entry — name + description for discovery.
#[derive(Debug, Serialize)]
pub struct CatalogEntry {
    pub name: String,
    pub description: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variants: Option<String>,
}

pub fn print_catalog(
    agents: &[CatalogEntry],
    skills: &[CatalogEntry],
    bootstrap: &[CatalogEntry],
    kind_filter: Option<&str>,
) {
    let show_agents =
        kind_filter.is_none() || kind_filter == Some("agents") || kind_filter == Some("agent");
    let show_skills =
        kind_filter.is_none() || kind_filter == Some("skills") || kind_filter == Some("skill");
    let show_bootstrap = kind_filter.is_none()
        || kind_filter == Some("bootstrap")
        || kind_filter == Some("bootstrap-doc");

    if show_agents && !agents.is_empty() {
        println!("AGENTS");
        for entry in agents {
            let variant_suffix = entry
                .variants
                .as_ref()
                .map(|variants| format!(" [variants: {variants}]"))
                .unwrap_or_default();
            if entry.description.is_empty() {
                println!("- {}{}", entry.name, variant_suffix);
            } else {
                println!("- {}{}: {}", entry.name, variant_suffix, entry.description);
            }
        }
    }

    if show_agents && !agents.is_empty() && show_skills && !skills.is_empty() {
        println!();
    }

    if show_skills && !skills.is_empty() {
        println!("SKILLS");
        for entry in skills {
            let variant_suffix = entry
                .variants
                .as_ref()
                .map(|variants| format!(" [variants: {variants}]"))
                .unwrap_or_default();
            if entry.description.is_empty() {
                println!("- {}{}", entry.name, variant_suffix);
            } else {
                println!("- {}{}: {}", entry.name, variant_suffix, entry.description);
            }
        }
    }

    if ((show_agents && !agents.is_empty()) || (show_skills && !skills.is_empty()))
        && show_bootstrap
        && !bootstrap.is_empty()
    {
        println!();
    }

    if show_bootstrap && !bootstrap.is_empty() {
        println!("BOOTSTRAP");
        for entry in bootstrap {
            if entry.description.is_empty() {
                println!("- {}", entry.name);
            } else {
                println!("- {}: {}", entry.name, entry.description);
            }
        }
    }

    if (show_agents
        && agents.is_empty()
        && show_skills
        && skills.is_empty()
        && show_bootstrap
        && bootstrap.is_empty())
        || (show_agents && !show_skills && agents.is_empty())
        || (show_skills && !show_agents && !show_bootstrap && skills.is_empty())
        || (show_bootstrap && !show_agents && !show_skills && bootstrap.is_empty())
    {
        println!("  no managed items");
    }
}

pub fn print_sync_report(report: &SyncReport, json: bool, no_upgrade_hint: bool, detail: bool) {
    if json {
        print_sync_report_json(report);
    } else {
        print_sync_report_human(report, no_upgrade_hint, detail);
    }
}

fn is_dry_run(report: &SyncReport) -> bool {
    report.dry_run
}

fn print_sync_report_json(report: &SyncReport) {
    print_json(&sync_report_json(report));
}

pub fn sync_report_json(report: &SyncReport) -> serde_json::Value {
    #[derive(Serialize)]
    struct JsonTargetOutcome {
        name: String,
        synced: usize,
        removed: usize,
        errors: Vec<String>,
    }

    #[derive(Serialize)]
    struct JsonReport<'a> {
        ok: bool,
        dry_run: bool,
        installed: usize,
        updated: usize,
        removed: usize,
        kept: usize,
        skipped: usize,
        dropped_targets: &'a [String],
        pending_targets: &'a [String],
        dropped_outputs: Vec<String>,
        native_emitted: usize,
        native_removed: usize,
        hook_files_rewritten: usize,
        mcp_files_changed: usize,
        upgrades_available: usize,
        upgrades: &'a [crate::sync::upgrades::VersionStep],
        dependencies_moved: &'a [crate::sync::upgrades::VersionStep],
        targets: Vec<JsonTargetOutcome>,
        diagnostics: Vec<Diagnostic>,
        engine_fallbacks: Vec<crate::resolve::EngineFallback>,
        #[serde(skip_serializing_if = "Option::is_none")]
        recovery_halt: Option<crate::sync::RecoveryHalt>,
    }

    let mut installed = 0;
    let mut updated = 0;
    let mut removed = 0;
    let mut kept = 0;
    let mut skipped = 0;

    for outcome in &report.applied.outcomes {
        match outcome.action {
            ActionTaken::Installed => installed += 1,
            ActionTaken::Updated => updated += 1,
            ActionTaken::Removed => removed += 1,
            ActionTaken::Kept => kept += 1,
            ActionTaken::Skipped => skipped += 1,
        }
    }

    let targets = report
        .target_outcomes
        .iter()
        .map(|outcome| JsonTargetOutcome {
            name: outcome.target.clone(),
            synced: outcome.items_synced,
            removed: outcome.items_removed,
            errors: outcome.errors.clone(),
        })
        .collect();

    serde_json::to_value(JsonReport {
        ok: report.recovery_halt.is_none(),
        dry_run: report.dry_run,
        installed,
        updated,
        removed,
        kept,
        skipped,
        dropped_targets: &report.dropped_targets,
        pending_targets: &report.pending_targets,
        dropped_outputs: report
            .dropped_outputs
            .iter()
            .map(|(root, dest)| format!("{root}/{dest}"))
            .collect(),
        native_emitted: report.native_emitted.len(),
        native_removed: report.native_removed.len(),
        hook_files_rewritten: report.hook_files_rewritten.len(),
        mcp_files_changed: report
            .config_files_changed
            .iter()
            .filter(|(_, _, kind)| *kind == crate::target::mcp_file::MCP_KIND)
            .count(),
        upgrades_available: report.upgrades.len(),
        upgrades: &report.upgrades,
        dependencies_moved: &report.dependency_moves,
        targets,
        diagnostics: report.diagnostics.clone(),
        engine_fallbacks: report.engine_fallbacks.clone(),
        recovery_halt: report.recovery_halt.clone(),
    })
    .unwrap_or_else(|_| serde_json::json!({}))
}

/// `Info` diagnostics print only when `detail` is set; JSON output keeps them all.
fn print_sync_report_human(report: &SyncReport, no_upgrade_hint: bool, detail: bool) {
    if let Some(halt) = &report.recovery_halt {
        let mut stderr = stderr_stream();
        let _ = stderr.set_color(ColorSpec::new().set_fg(Some(Color::Yellow)));
        let _ = writeln!(stderr, "  recovery halted before materialization");
        let _ = stderr.reset();
        for persisted in &halt.persisted {
            let _ = writeln!(stderr, "  {persisted}");
        }
        for blocker in &halt.blockers {
            let _ = writeln!(
                stderr,
                "  blocked by {}@{} (hooks: {})",
                blocker.package,
                blocker.version,
                blocker.hook_names.join(", ")
            );
            let _ = writeln!(stderr, "  {}", blocker.guidance);
            let _ = writeln!(stderr, "  suggested: `{}`", blocker.suggested_command);
        }
        let _ = writeln!(stderr, "  {}", halt.next_step);
        drop(stderr);
        print_diagnostics(&report.diagnostics, detail);
        return;
    }

    // Diagnostics go to stderr so machine-readable stdout remains stable. They come before the
    // lists of what changed: a misspelt `targets` is read before the sync removes what that
    // leaves unnamed.
    print_diagnostics(&report.diagnostics, detail);
    let mut stdout = stdout_stream();

    let mut installed = 0usize;
    let mut updated = 0usize;
    let mut removed = 0usize;
    let mut kept = 0usize;

    for outcome in &report.applied.outcomes {
        match outcome.action {
            ActionTaken::Installed => {
                installed += 1;
                print_action_line(&mut stdout, "+", Color::Green, outcome);
            }
            ActionTaken::Updated => {
                updated += 1;
                print_action_line(&mut stdout, "~", Color::Yellow, outcome);
            }
            ActionTaken::Removed => {
                removed += 1;
                print_action_line(&mut stdout, "-", Color::Red, outcome);
            }
            ActionTaken::Kept => {
                kept += 1;
            }
            ActionTaken::Skipped => {}
        }
    }

    for (target_root, dest_path) in &report.dropped_outputs {
        let _ = stdout.set_color(ColorSpec::new().set_fg(Some(Color::Red)));
        let _ = write!(stdout, "  - ");
        let _ = stdout.reset();
        let _ = writeln!(stdout, "{target_root}/{dest_path}");
    }
    let native_emitted = report.native_emitted.len();
    let native_removed = report.native_removed.len();
    for (target_root, dest_path) in &report.native_removed {
        print_native_line(&mut stdout, "-", Color::Red, target_root, dest_path);
    }
    for (target_root, dest_path, change) in &report.native_emitted {
        let (prefix, color) = match change {
            crate::lock::NativeOutputChange::Added => ("+", Color::Green),
            crate::lock::NativeOutputChange::Updated => ("~", Color::Yellow),
        };
        print_native_line(&mut stdout, prefix, color, target_root, dest_path);
    }
    let hook_files = report.hook_files_rewritten.len();
    for (target_root, dest_path) in &report.hook_files_rewritten {
        let _ = stdout.set_color(ColorSpec::new().set_fg(Some(Color::Green)));
        let _ = write!(stdout, "  ~ ");
        let _ = stdout.reset();
        let _ = writeln!(stdout, "{target_root}/{dest_path} (generated hook file)");
    }

    let config_files = report.config_files_changed.len();
    for (target_root, file, kind) in &report.config_files_changed {
        let _ = stdout.set_color(ColorSpec::new().set_fg(Some(Color::Green)));
        let _ = write!(stdout, "  ~ ");
        let _ = stdout.reset();
        let _ = writeln!(stdout, "{file} ({}, {target_root})", kind.plural);
    }

    // Copies into target directories (`.claude/skills/...`) that no action outcome names, such as
    // those a newly added target gets.
    let target_written: usize = report.target_outcomes.iter().map(|o| o.items_synced).sum();
    let target_removed: usize = report.target_outcomes.iter().map(|o| o.items_removed).sum();

    let _ = writeln!(stdout);
    let dry = is_dry_run(report);
    if installed > 0 {
        if dry {
            let _ = writeln!(stdout, "  would install {installed} new items");
        } else {
            let _ = writeln!(stdout, "  installed   {installed} new items");
        }
    }
    if updated > 0 {
        if dry {
            let _ = writeln!(stdout, "  would update  {updated} items");
        } else {
            let _ = writeln!(stdout, "  updated     {updated} items");
        }
    }
    if removed > 0 {
        if dry {
            let _ = writeln!(stdout, "  would remove  {removed} orphans");
        } else {
            let _ = writeln!(stdout, "  removed     {removed} orphans");
        }
    }
    if !report.dropped_targets.is_empty() {
        let targets = report.dropped_targets.join(", ");
        let verb = if dry { "would remove" } else { "removed    " };
        let _ = writeln!(
            stdout,
            "  {verb} what Mars installed in {targets}, which `targets` no longer names"
        );
    }
    if !report.pending_targets.is_empty() {
        let _ = writeln!(
            stdout,
            "  pending     what Mars installed in {} could not be removed; the next sync retries",
            report.pending_targets.join(", ")
        );
    }
    if native_emitted > 0 {
        if dry {
            let _ = writeln!(stdout, "  would emit   {native_emitted} native agents");
        } else {
            let _ = writeln!(stdout, "  emitted     {native_emitted} native agents");
        }
    }
    if native_removed > 0 {
        if dry {
            let _ = writeln!(stdout, "  would remove {native_removed} native agents");
        } else {
            let _ = writeln!(stdout, "  removed     {native_removed} native agents");
        }
    }
    if hook_files > 0 {
        if dry {
            let _ = writeln!(stdout, "  would write {hook_files} generated hook files");
        } else {
            let _ = writeln!(stdout, "  wrote       {hook_files} generated hook files");
        }
    }
    if target_written > 0 {
        let noun = if target_written == 1 { "file" } else { "files" };
        let _ = writeln!(stdout, "  wrote       {target_written} target {noun}");
    }
    if target_removed > 0 {
        let noun = if target_removed == 1 { "file" } else { "files" };
        let _ = writeln!(stdout, "  removed     {target_removed} target {noun}");
    }
    if config_files > 0 {
        let noun = if config_files == 1 { "file" } else { "files" };
        if dry {
            let _ = writeln!(stdout, "  would update {config_files} config {noun}");
        } else {
            let _ = writeln!(stdout, "  updated     {config_files} config {noun}");
        }
    }
    for step in &report.dependency_moves {
        let verb = if dry { "would move" } else { "moved     " };
        let _ = writeln!(stdout, "  {verb} {}", step.describe());
    }
    if kept > 0 {
        let _ = writeln!(stdout, "  kept        {kept} locally modified");
    }

    let changed = installed > 0
        || updated > 0
        || removed > 0
        || !report.dropped_targets.is_empty()
        || !report.pending_targets.is_empty()
        || native_emitted > 0
        || native_removed > 0
        || hook_files > 0
        || config_files > 0
        || target_written > 0
        || target_removed > 0
        || !report.dependency_moves.is_empty();
    if !changed && kept == 0 && !report.diagnostics.iter().any(Diagnostic::blocks_up_to_date) {
        // `--diff` compares the items and the config entries it previews, not every file a
        // real sync rewrites, so it cannot promise the project is up to date.
        let line = if dry {
            "no pending changes found"
        } else {
            "already up to date"
        };
        let _ = stdout.set_color(ColorSpec::new().set_fg(Some(Color::Green)));
        let _ = writeln!(stdout, "  {line}");
        let _ = stdout.reset();
    } else if report.user_level && changed && !dry {
        let _ = writeln!(
            stdout,
            "  projects install the change on their next `{}`",
            crate::types::managed_cmd("mars sync")
        );
    }

    let mut stderr = stderr_stream();

    if !report.upgrades.is_empty() && !report.dry_run && !no_upgrade_hint {
        let noun = if report.upgrades.len() == 1 {
            "upgrade"
        } else {
            "upgrades"
        };
        let _ = stderr.set_color(ColorSpec::new().set_fg(Some(Color::Cyan)));
        let _ = writeln!(
            stderr,
            "  ℹ {} {noun} available — run `{cmd}` to update",
            report.upgrades.len(),
            cmd = managed_cmd("mars upgrade"),
        );
        for step in &report.upgrades {
            let _ = writeln!(stderr, "      {}", step.describe());
        }
        let _ = stderr.reset();
    }
}

fn print_action_line(
    stdout: &mut StandardStream,
    prefix: &str,
    color: Color,
    outcome: &ActionOutcome,
) {
    let _ = stdout.set_color(ColorSpec::new().set_fg(Some(color)));
    let _ = write!(stdout, "  {prefix} ");
    let _ = stdout.reset();
    let _ = writeln!(stdout, "{} ({})", outcome.dest_path, outcome.item_id.kind);
}

fn print_native_line(
    stdout: &mut StandardStream,
    prefix: &str,
    color: Color,
    target_root: &str,
    dest_path: &str,
) {
    let _ = stdout.set_color(ColorSpec::new().set_fg(Some(color)));
    let _ = write!(stdout, "  {prefix} ");
    let _ = stdout.reset();
    let _ = writeln!(stdout, "{target_root}/{dest_path} (native agent)");
}

pub fn print_list(entries: &[ListEntry], json: bool) {
    if json {
        println!("{}", serde_json::to_string(entries).unwrap_or_default());
    } else {
        print_list_human(entries);
    }
}

fn print_list_human(entries: &[ListEntry]) {
    if entries.is_empty() {
        println!("  no managed items");
        return;
    }

    let source_w = entries
        .iter()
        .map(|e| e.source.len())
        .max()
        .unwrap_or(6)
        .max(6);
    let item_w = entries
        .iter()
        .map(|e| e.item.len())
        .max()
        .unwrap_or(4)
        .max(4);
    let version_w = entries
        .iter()
        .map(|e| e.version.len())
        .max()
        .unwrap_or(7)
        .max(7);

    println!(
        "{:<source_w$}  {:<item_w$}  {:<version_w$}  STATUS",
        "SOURCE", "ITEM", "VERSION"
    );

    let mut stdout = stdout_stream();
    for entry in entries {
        let _ = write!(
            stdout,
            "{:<source_w$}  {:<item_w$}  {:<version_w$}  ",
            entry.source, entry.item, entry.version
        );
        let color = match entry.status.as_str() {
            "ok" => Color::Green,
            "modified" => Color::Yellow,
            "conflicted" => Color::Red,
            _ => Color::White,
        };
        let _ = stdout.set_color(ColorSpec::new().set_fg(Some(color)));
        let _ = writeln!(stdout, "{}", entry.status);
        let _ = stdout.reset();
    }
}

pub fn print_doctor(diagnostics: &[Diagnostic], json: bool) {
    use crate::diagnostic::DiagnosticLevel;
    let of = |level: DiagnosticLevel| {
        diagnostics
            .iter()
            .filter(move |diagnostic| diagnostic.level == level)
    };
    let errors = of(DiagnosticLevel::Error).count();
    let warnings = of(DiagnosticLevel::Warning).count();
    if json {
        // `errors` and `warnings` keep the shape older builds printed; `diagnostics` adds the code.
        #[derive(Serialize)]
        struct DoctorReport<'a> {
            ok: bool,
            errors: Vec<&'a str>,
            warnings: Vec<&'a str>,
            diagnostics: &'a [Diagnostic],
        }
        let messages = |level| of(level).map(|d| d.message.as_str()).collect();
        let report = DoctorReport {
            ok: errors == 0,
            errors: messages(DiagnosticLevel::Error),
            warnings: messages(DiagnosticLevel::Warning),
            diagnostics,
        };
        print_json(&report);
    } else if diagnostics.is_empty() {
        let mut stdout = stdout_stream();
        let _ = stdout.set_color(ColorSpec::new().set_fg(Some(Color::Green)));
        let _ = writeln!(stdout, "  all checks passed");
        let _ = stdout.reset();
    } else {
        let mut stdout = stdout_stream();
        // Warnings first, then errors, as before; notes last.
        for level in [
            DiagnosticLevel::Warning,
            DiagnosticLevel::Error,
            DiagnosticLevel::Info,
        ] {
            let (color, mark) = match level {
                DiagnosticLevel::Warning => (Color::Yellow, "⚠"),
                DiagnosticLevel::Error => (Color::Red, "✗"),
                DiagnosticLevel::Info => (Color::Cyan, "ℹ"),
            };
            for diagnostic in of(level) {
                let _ = stdout.set_color(ColorSpec::new().set_fg(Some(color)));
                let _ = write!(stdout, "  {mark} ");
                let _ = stdout.reset();
                let _ = writeln!(stdout, "{}", diagnostic.message);
            }
        }
        let _ = writeln!(stdout);
        if warnings > 0 {
            let _ = writeln!(stdout, "  {warnings} warning(s)");
        }
        if errors > 0 {
            let _ = writeln!(stdout, "  {errors} error(s)");
        }
    }
}

/// Print one JSON document. An object gets the `root` the command ran against
/// (`Layout::root_json`), so every output names its root the same way; a top-level array
/// (`mars list`, `mars outdated`) keeps the shape hosts already parse.
pub fn print_json<T: Serialize>(value: &T) {
    println!("{}", with_root(value));
}

/// As [`print_json`], indented.
pub fn print_json_pretty<T: Serialize>(value: &T) {
    println!(
        "{}",
        serde_json::to_string_pretty(&with_root(value)).unwrap_or_default()
    );
}

/// An object also gets the run's notices (`diagnostic::take_notices`), appended to its
/// `diagnostics`; an array has no place for them, so they go to stderr.
fn with_root<T: Serialize>(value: &T) -> serde_json::Value {
    let mut value = serde_json::to_value(value).unwrap_or_default();
    let serde_json::Value::Object(map) = &mut value else {
        return value;
    };
    if let Some(root) = crate::layout::run_root() {
        map.insert("root".into(), root.root_json());
    }
    if !matches!(
        map.get("diagnostics"),
        None | Some(serde_json::Value::Array(_))
    ) {
        return value;
    }
    let notices = crate::diagnostic::take_notices();
    if !notices.is_empty()
        && let serde_json::Value::Array(diagnostics) = map
            .entry("diagnostics")
            .or_insert_with(|| serde_json::Value::Array(Vec::new()))
    {
        diagnostics.extend(notices.iter().map(|notice| serde_json::json!(notice)));
    }
    value
}

/// Show the notices the run raised and nothing has shown yet (`diagnostic::take_notices`):
/// called by dispatch when the command is done, and before its error.
pub fn print_notices() {
    print_diagnostics(&crate::diagnostic::take_notices(), false);
}

pub fn print_success(msg: &str) {
    narrate(Some((Color::Green, "✓")), msg);
}

/// The one printer of diagnostics. `detail` asks for what is otherwise left out: see
/// [`Diagnostic::shown`].
pub fn print_diagnostics(diagnostics: &[Diagnostic], detail: bool) {
    write_diagnostics(diagnostics, detail, false);
}

/// [`print_diagnostics`] with detail on, each line carrying its `[code]` and `(context)`:
/// `mars validate`, whose output names the rule and the setting that fired.
pub fn print_tagged_diagnostics(diagnostics: &[Diagnostic]) {
    write_diagnostics(diagnostics, true, true);
}

fn write_diagnostics(diagnostics: &[Diagnostic], detail: bool, tagged: bool) {
    let mut stderr = stderr_stream();
    for diag in diagnostics.iter().filter(|diag| diag.shown(detail)) {
        let color = match diag.level {
            crate::diagnostic::DiagnosticLevel::Error => Color::Red,
            crate::diagnostic::DiagnosticLevel::Warning => Color::Yellow,
            crate::diagnostic::DiagnosticLevel::Info => Color::Cyan,
        };
        let _ = stderr.set_color(ColorSpec::new().set_fg(Some(color)));
        let _ = writeln!(stderr, "  {}", diag.line(tagged));
        let _ = stderr.reset();
    }
}

/// What `--json` carries in `warnings`: the lines a text run prints.
pub fn shown_messages(warnings: &[Diagnostic]) -> Vec<&str> {
    warnings
        .iter()
        .filter(|warning| warning.shown(false))
        .map(|warning| warning.message.as_str())
        .collect()
}

/// A warning from a command that has no collector of its own: built here, shown by
/// [`print_diagnostics`] like any other.
pub fn warn(code: &'static str, message: impl Into<String>) {
    print_diagnostics(&[Diagnostic::warning(code, message)], false);
}

/// The closing line of `validate`, which counts warnings it has already listed.
pub fn print_warn(msg: &str) {
    narrate(Some((Color::Yellow, "⚠")), msg);
}

pub fn print_error(msg: &str) {
    narrate(Some((Color::Red, "✗")), msg);
}

pub fn print_note(msg: &str) {
    narrate(Some((Color::Cyan, "ℹ")), msg);
}

pub fn print_info(msg: &str) {
    narrate(None, msg);
}

/// Under `--json`, stdout carries exactly one JSON document, so human narration moves to stderr.
static JSON_MODE: AtomicBool = AtomicBool::new(false);

/// Called once from dispatch, before any command output.
pub fn set_json_mode(json: bool) {
    JSON_MODE.store(json, Ordering::Relaxed);
}

/// Write one human-readable status line: stdout normally, stderr under `--json`.
fn narrate(marker: Option<(Color, &str)>, msg: &str) {
    let mut out = if JSON_MODE.load(Ordering::Relaxed) {
        stderr_stream()
    } else {
        stdout_stream()
    };
    match marker {
        Some((color, glyph)) => {
            let _ = out.set_color(ColorSpec::new().set_fg(Some(color)));
            let _ = write!(out, "  {glyph} ");
            let _ = out.reset();
        }
        None => {
            let _ = write!(out, "  ");
        }
    }
    let _ = writeln!(out, "{msg}");
}

/// A description with its note after it in brackets, as a catalog row shows them.
pub(super) fn with_note(description: &str, note: Option<&str>) -> String {
    match note {
        Some(note) if description.is_empty() => format!("[{note}]"),
        Some(note) => format!("{description} [{note}]"),
        None => description.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(engine_fallbacks: Vec<crate::resolve::EngineFallback>) -> SyncReport {
        SyncReport {
            applied: crate::sync::apply::ApplyResult {
                outcomes: Vec::new(),
            },
            diagnostics: Vec::new(),
            dependency_changes: Vec::new(),
            upgrades: Vec::new(),
            dependency_moves: Vec::new(),
            target_outcomes: Vec::new(),
            dry_run: false,
            dropped_targets: Vec::new(),
            pending_targets: Vec::new(),
            dropped_outputs: Vec::new(),
            native_emitted: Vec::new(),
            native_removed: Vec::new(),
            hook_files_rewritten: Vec::new(),
            config_files_changed: Vec::new(),
            recovery_halt: None,
            engine_fallbacks,
            user_level: false,
        }
    }

    #[test]
    fn sync_json_reports_engine_fallback_details() {
        let fallback = crate::resolve::EngineFallback {
            source: "base".into(),
            skipped: vec![crate::resolve::EngineFallbackSkippedVersion {
                version: "2.0.0".into(),
                requirements: vec![crate::resolve::EngineFallbackRequirement {
                    engine: "mars".into(),
                    requirement: ">=0.12".into(),
                }],
            }],
            selected_version: "1.5.0".into(),
            engines: vec!["mars".into()],
        };

        assert_eq!(
            sync_report_json(&report(vec![fallback]))["engine_fallbacks"],
            serde_json::json!([{
                "source": "base",
                "skipped": [{
                    "version": "2.0.0",
                    "requirements": [{"engine": "mars", "requirement": ">=0.12"}]
                }],
                "selected_version": "1.5.0",
                "engines": ["mars"]
            }])
        );
    }

    #[test]
    fn sync_json_has_empty_engine_fallbacks_without_fallback() {
        assert_eq!(
            sync_report_json(&report(Vec::new()))["engine_fallbacks"],
            serde_json::json!([])
        );
    }
}
