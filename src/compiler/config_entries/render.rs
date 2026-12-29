//! Hook preflight: read, validate and render every selected hook once, before any mutation.
//! Compile reuses the result.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::install_dir::{InstallDirs, PlacedHook};
use crate::compiler::hooks::{HookRank, ParsedHookItem, error_message};
use crate::diagnostic::DiagnosticCollector;
use crate::lock::RecordRef;
use crate::sync::package_dir::PackageDir;
use crate::sync::target::SelectedHook;
use crate::target::mcp_file::MCP_KIND;
use crate::target::plugin::HOOK_ENTRY_KIND;
use crate::target::{HOOK_KEY_PREFIX, HookEntry, TargetSpec};
use crate::types::MarsContext;
use mars_schema::hooks::render::Skip;
use mars_schema::hooks::{HookOutput, MergeOutput, Origin, TreeHooks};

pub(crate) struct RenderedHooks(HashMap<String, PlacedHook>);

impl RenderedHooks {
    pub(crate) fn get(&self, dir: &PackageDir) -> &PlacedHook {
        self.0
            .get(dir.canonical().as_str())
            .expect("preflight rendered every selected hook")
    }
}

/// This is deliberately separate from config emission so an invalid hook
/// cannot leave canonical or target state partially mutated.
pub(crate) fn preflight_config_entries(
    ctx: &MarsContext,
    targeted: &crate::sync::TargetedState,
    diag: &mut DiagnosticCollector,
) -> Result<RenderedHooks, crate::error::MarsError> {
    use crate::compiler::hooks::load_output;
    use crate::error::{ConfigError, MarsError};
    use mars_schema::hooks::Tokens;

    let resolved = &targeted.resolved;
    let mut errors = Vec::new();
    let mut rendered = HashMap::new();
    let dirs = InstallDirs::new(&ctx.layout, &resolved.loaded.config);
    let mut reported: HashMap<(String, String), Vec<Skip>> = HashMap::new();
    // Targets whose keyed files and hook files this sync reads: those the old lock has records
    // on, those with something selected, and a managed target's fixed entries.
    let managed =
        crate::config::targets::managed_targets(&resolved.loaded.effective.project.settings);
    let mut keyed_touched: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
    let mut hook_targets: BTreeSet<String> = BTreeSet::new();
    for target in &managed {
        for (kind, _) in crate::target::spec(target)
            .into_iter()
            .flat_map(|spec| spec.fixed_entries(&ctx.layout))
        {
            keyed_touched
                .entry(target.clone())
                .or_default()
                .insert(kind.key_prefix);
        }
    }
    for (target, records) in &resolved.loaded.old_lock.installed.config_entries {
        for (kind, _) in crate::target::spec(target)
            .into_iter()
            .flat_map(|spec| spec.keyed_sections())
        {
            if records.keys().any(|key| key.starts_with(kind.key_prefix)) {
                keyed_touched
                    .entry(target.clone())
                    .or_default()
                    .insert(kind.key_prefix);
            }
        }
        if records.keys().any(|key| key.starts_with(HOOK_KEY_PREFIX)) {
            hook_targets.insert(target.clone());
        }
    }
    for target in targeted.target.selected_mcp_targets() {
        keyed_touched
            .entry(target.to_string())
            .or_default()
            .insert(MCP_KIND.key_prefix);
    }
    for hook in targeted.target.selected_hooks() {
        let target = hook.dir.target().to_string();
        if mars_schema::hooks::targets::target(&target).is_some_and(|t| t.keyed_path().is_some()) {
            keyed_touched
                .entry(target.clone())
                .or_default()
                .insert(HOOK_ENTRY_KIND.key_prefix);
        }
        hook_targets.insert(target);
    }
    for target_name in keyed_touched
        .keys()
        .chain(hook_targets.iter())
        .collect::<BTreeSet<_>>()
    {
        let target_dir = ctx.layout.target(target_name);
        if let Err(error) = validate_destination_path(ctx.layout.root(), &target_dir, true) {
            errors.push(error);
            continue;
        }
        let Some(spec) = crate::target::spec(target_name) else {
            continue;
        };
        for (kind, location) in spec.keyed_sections() {
            if !keyed_touched
                .get(target_name)
                .is_some_and(|kinds| kinds.contains(kind.key_prefix))
            {
                continue;
            }
            let path = ctx.layout.file(location.path);
            if let Err(error) = validate_destination_path(ctx.layout.root(), &path, false) {
                errors.push(error);
            } else if let Err(error) = crate::target::keyed_entries::validate(&location, &path) {
                errors.push(format!(
                    "target `{target_name}` reads {} from `{}`: {}",
                    kind.plural,
                    location.path,
                    error_message(error)
                ));
            }
        }
        if hook_targets.contains(target_name)
            && let Some(merge) = super::merge_file(target_name)
        {
            let path = target_dir.join(merge.file);
            if let Err(error) = validate_destination_path(ctx.layout.root(), &path, false) {
                errors.push(error);
            }
            if let Err(error) = crate::target::hook_file::validate(&path) {
                errors.push(error_message(error));
            }
        }
    }
    // A translated hook's command runs `mars` the way this sync was run: through
    // `meridian mars` when Meridian ran it, so the command outlives the venv whose `mars`
    // happened to run, else the `mars` that wrote it, by absolute path.
    let mars_command: Vec<String> = if ctx.meridian.is_some() {
        vec!["meridian".into(), "mars".into()]
    } else {
        invoked_exe()
            .map(|path| path.to_string_lossy().into_owned())
            .into_iter()
            .collect()
    };
    for SelectedHook { dir, item, .. } in targeted.target.selected_hooks() {
        let target_name = dir.target();
        let Some(target) = mars_schema::hooks::targets::target(target_name) else {
            errors.push(format!(
                "hook `{}`: target `{target_name}` has no native hook mechanism",
                item.def.name
            ));
            continue;
        };
        let placed = dirs.hook(&dir.native(), target, |hook_dir| {
            let tokens = Tokens {
                hook_dir,
                hook_target: target_name,
                mars_command: &mars_command,
                ..Default::default()
            };
            load_output(item, target, &tokens)
        });
        let placed = match placed {
            Ok(placed) => placed,
            Err(error) => {
                errors.push(error_message(error));
                continue;
            }
        };
        let output = &placed.output;
        match output {
            HookOutput::Merge(merged) | HookOutput::Keyed(merged) => {
                for file in &merged.files {
                    let destination = ctx.layout.in_target(target_name, &file.path);
                    if let Err(error) =
                        validate_destination_path(ctx.layout.root(), &destination, false)
                    {
                        errors.push(error);
                    }
                }
                for limit in &merged.answer_limits {
                    diag.hold_warning(
                        RecordRef::Item(dir.lock_key()),
                        "hook-answer-unsupported",
                        format!(
                            "hook `{}` from `{}`: `{target_name}` `{}`: {}",
                            item.def.name,
                            crate::layer::source_label(&item.source_name),
                            limit.event.as_deref().unwrap_or(""),
                            limit.reason,
                        ),
                    );
                }
                for event in &merged.unchecked_events {
                    diag.warn_advisory("hook-event-unchecked", format!("hook `{}` passes unknown event `{event}` through verbatim to `{target_name}` because `unchecked = true`", item.def.name));
                }
                for event in &merged.skipped_events {
                    diag.hold_warning(RecordRef::Item(dir.lock_key()), "hook-event-skipped", format!("hook `{}` from `{}`: skipping unknown event `{event}` for `{target_name}`; its other events are installed", item.def.name, crate::layer::source_label(&item.source_name)));
                }
                if let Some(native_hook) = item.native_hook(target_name) {
                    for event in &merged.overrides {
                        diag.info("hook-native-overrides", format!("hook `{}` from `{}`: `{target_name}` native hook `{}` replaces the generated `{event}` entries", item.def.name, crate::layer::source_label(&item.source_name), native_hook.file));
                    }
                }
            }
            HookOutput::File(files) => {
                let mut valid = true;
                for file in &files.files {
                    let destination = ctx.layout.in_target(target_name, &file.path);
                    if let Err(error) =
                        validate_destination_path(ctx.layout.root(), &destination, false)
                    {
                        errors.push(error);
                        valid = false;
                    }
                }
                if !valid {
                    continue;
                }
                if files.has_native_hook_beside_generated() {
                    diag.info(
                        "hook-native-beside-generated",
                        format!(
                            "hook `{}` from `{}`: `{target_name}` native hook `{}` is installed next to the file generated from `[hooks]`; to replace the generated hook, put `{target_name}` in `skip-targets`",
                            item.def.name,
                            crate::layer::source_label(&item.source_name),
                            item.native_hook(target_name).map_or("", |f| f.file.as_str()),
                        ),
                    );
                }
                for limit in &files.answer_limits {
                    diag.hold_warning(
                        RecordRef::Item(dir.lock_key()),
                        "hook-answer-unsupported",
                        format!(
                            "hook `{}` from `{}`: `{target_name}` `{}`: {}",
                            item.def.name,
                            crate::layer::source_label(&item.source_name),
                            limit.event.as_deref().unwrap_or(""),
                            limit.reason,
                        ),
                    );
                }
                if let Some(problem) = files.native_hook_problem {
                    diag.warn_advisory(
                        "hook-native-contract",
                        format!(
                            "hook `{}` from `{}`: `{target_name}` native hook `{}` {problem}; the native hook will still be installed",
                            item.def.name,
                            crate::layer::source_label(&item.source_name),
                            item.native_hook(target_name).map_or("", |f| f.file.as_str()),
                        ),
                    );
                }
            }
        }
        reported.insert(
            (hook_key(item), target_name.to_owned()),
            output.skips().to_vec(),
        );
        rendered.insert(dir.canonical().as_str().to_string(), placed);
    }
    if errors.is_empty() {
        report_skips(
            targeted,
            &crate::config::targets::managed_targets(&resolved.loaded.effective.project.settings),
            reported,
            diag,
        );
        Ok(RenderedHooks(rendered))
    } else {
        Err(MarsError::Config(ConfigError::Invalid {
            message: errors.join("\n"),
        }))
    }
}

/// What a hook's `[hooks]` leaves out on each managed target, one line per hook and target. A
/// line concerns the hook's item on that target, or its empty record there when the target took
/// none of it (`TargetState::unplaced_hook_losses`).
fn report_skips(
    targeted: &crate::sync::TargetedState,
    managed: &[String],
    mut reported: HashMap<(String, String), Vec<Skip>>,
    diag: &mut DiagnosticCollector,
) {
    let mut seen = BTreeSet::new();
    for item in targeted.target.accepted_hooks() {
        if item.def.portable().is_none() || !seen.insert(hook_key(item)) {
            continue;
        }
        for target in managed.iter().filter(|target| {
            crate::layer::offered_to(&item.source_name, mars_schema::item::ItemKind::Hook, target)
                && !targeted.target.hook_yielded(item, target)
        }) {
            let skips = reported
                .remove(&(hook_key(item), target.clone()))
                .unwrap_or_else(|| item.def.skips_for(target));
            if skips.is_empty() {
                continue;
            }
            let lines: Vec<String> = skips.iter().map(skip_text).collect();
            let from = from_source(item);
            let record = RecordRef::Item(targeted.target.placed_hook(item, target).map_or_else(
                || crate::lock::unplaced_hook_key(&item.def.name, target),
                PackageDir::lock_key,
            ));
            diag.hold_warning(
                record,
                "hook-event-skipped",
                format!(
                    "hook `{}`{from}: `{target}` {}",
                    item.def.name,
                    lines.join("; ")
                ),
            );
        }
    }
}

/// ` from `<source>`` for a hook the project did not write itself.
pub(super) fn from_source(item: &ParsedHookItem) -> String {
    match item.origin {
        Origin::Local => String::new(),
        Origin::Dependency => {
            format!(" from `{}`", crate::layer::source_label(&item.source_name))
        }
    }
}

pub(crate) fn skip_text(skip: &Skip) -> String {
    match &skip.event {
        Some(event) => format!("does not run `{event}`: {}", skip.reason),
        None => format!("gets no generated hooks: {}", skip.reason),
    }
}

fn hook_key(item: &ParsedHookItem) -> String {
    format!("{}/{}", item.source_name, item.def.name)
}

/// Lowered hooks for a plugin tree: merge entries (Claude), keyed entries (Antigravity), or empty
/// for a file-based tree (OpenCode renders its own hook adapters).
#[derive(Default)]
pub(crate) struct PluginHooks {
    pub merge: Vec<HookEntry>,
    pub keyed: Vec<crate::target::keyed_entries::Rendered>,
}

/// Lower one keyed hook output into its config entry.
pub(crate) fn lower_keyed_output(
    item: &ParsedHookItem,
    output: &MergeOutput,
) -> crate::target::keyed_entries::Rendered {
    crate::target::keyed_entries::Rendered {
        name: item.def.name.clone(),
        value: output.keyed_value(),
    }
}

/// The caller supplies each hook's directory token: the replacement for
/// `${MARS_HOOK_DIR}` in its native hook.
/// `${MARS_HOOK_TARGET}` is `plugin` when a tree is shared across harnesses, else the target root.
/// Returns the lowered entries and, for a native-only tree, the names of hooks whose `[hooks]`
/// events it left out (reported by `build::plugin::support`).
pub(crate) fn lower_plugin_hooks(
    hooks: &[(String, &SelectedHook)],
    target: &TargetSpec,
    tree_hooks: TreeHooks,
    diag: &mut DiagnosticCollector,
) -> (PluginHooks, Vec<String>) {
    let name = target.name();
    let Some(target) = mars_schema::hooks::targets::target(&name)
        .filter(|t| t.merge_file().is_some() || t.keyed_path().is_some())
    else {
        return (PluginHooks::default(), Vec::new());
    };
    let hook_target = if matches!(tree_hooks, TreeHooks::Shared(_)) {
        "plugin"
    } else {
        target.root
    };
    let mut merge_outputs = Vec::new();
    let mut keyed = Vec::new();
    let mut unreplaced_translated = Vec::new();
    for (dir, hook) in hooks {
        let item = &hook.item;
        let tokens = mars_schema::hooks::Tokens {
            hook_dir: dir,
            hook_target,
            ..Default::default()
        };
        match crate::compiler::hooks::load_plugin_output(item, target, tree_hooks, &tokens) {
            Ok(HookOutput::Merge(output)) => {
                emit_plugin_hook_diagnostics(item, &name, &output, diag);
                merge_outputs.push((*hook, output));
            }
            Ok(HookOutput::Keyed(output)) => {
                emit_plugin_hook_diagnostics(item, &name, &output, diag);
                if tree_hooks == TreeHooks::NativeOnly
                    && item
                        .def
                        .has_unreplaced_portable_events(target, &output.events)
                {
                    unreplaced_translated.push(item.def.name.clone());
                }
                keyed.push(lower_keyed_output(item, &output));
            }
            Ok(HookOutput::File(_)) => {}
            Err(error) => crate::compiler::hooks::report_native_hook(item, &error, diag),
        }
    }
    let merge_refs: Vec<_> = merge_outputs
        .iter()
        .map(|(hook, output)| (*hook, output))
        .collect();
    (
        PluginHooks {
            merge: lower_merge_outputs(&merge_refs, Vec::new()),
            keyed,
        },
        unreplaced_translated,
    )
}

fn emit_plugin_hook_diagnostics(
    item: &ParsedHookItem,
    target_name: &str,
    output: &MergeOutput,
    diag: &mut DiagnosticCollector,
) {
    let source_label = crate::layer::source_label(&item.source_name);
    let tree = target_name.trim_start_matches('.');
    for skip in &output.skips {
        diag.warn_advisory(
            "hook-event-skipped",
            format!(
                "hook `{}` from `{source_label}`: the `{tree}` plugin tree {}",
                item.def.name,
                skip_text(skip)
            ),
        );
    }
    for limit in &output.answer_limits {
        diag.warn_advisory(
            "hook-answer-unsupported",
            format!(
                "hook `{}` from `{source_label}`: the `{tree}` plugin tree `{}`: {}",
                item.def.name,
                limit.event.as_deref().unwrap_or(""),
                limit.reason,
            ),
        );
    }
    for event in &output.unchecked_events {
        diag.warn_advisory(
            "hook-event-unchecked",
            format!(
                "hook `{}` passes unknown event `{event}` through verbatim to the `{tree}` plugin tree because `unchecked = true`",
                item.def.name
            ),
        );
    }
    for event in &output.skipped_events {
        diag.warn_advisory(
            "hook-event-skipped",
            format!(
                "hook `{}` from `{source_label}`: skipping unknown event `{event}` for the `{tree}` plugin tree; its other events are installed",
                item.def.name
            ),
        );
    }
}

/// Order validated merge outputs, and the entries of kept hooks (each with the rank it
/// had), deterministically and lower them to one entry per (hook, event). This sort is the
/// only source of order in a target's file.
pub(crate) fn lower_merge_outputs(
    outputs: &[(&SelectedHook, &MergeOutput)],
    kept: Vec<(HookRank, HookEntry)>,
) -> Vec<HookEntry> {
    let mut contributions: Vec<(HookRank, HookEntry)> = kept;
    for (hook, output) in outputs {
        contributions.extend(
            output
                .events
                .iter()
                .filter(|(_, entries)| !entries.is_empty())
                .map(|(event, entries)| {
                    (
                        hook.rank,
                        HookEntry {
                            name: hook.item.def.name.clone(),
                            native_event: event.clone(),
                            // `to_json` sorts keys: the bytes mars has always written.
                            entries: entries.iter().map(|entry| entry.to_json()).collect(),
                        },
                    )
                }),
        );
    }
    contributions.sort_by(|(left_rank, left), (right_rank, right)| {
        (left_rank, &left.name, &left.native_event).cmp(&(
            right_rank,
            &right.name,
            &right.native_event,
        ))
    });
    contributions.into_iter().map(|(_, entry)| entry).collect()
}

fn validate_destination_path(
    root: &std::path::Path,
    destination: &std::path::Path,
    directory: bool,
) -> Result<(), String> {
    let relative = destination.strip_prefix(root).unwrap_or(destination);
    let mut current = root.to_path_buf();
    let components: Vec<_> = relative.components().collect();
    for (index, component) in components.iter().enumerate() {
        current.push(component);
        let is_destination = index + 1 == components.len();
        let Ok(metadata) = std::fs::metadata(&current) else {
            continue;
        };
        let expects_directory = !is_destination || directory;
        if metadata.is_dir() != expects_directory {
            let expected = if expects_directory {
                "directory"
            } else {
                "file"
            };
            return Err(format!(
                "destination `{}` must be a {expected}",
                current.display()
            ));
        }
    }
    Ok(())
}

/// The path this `mars` was invoked by, when that is a link to the running binary: a Homebrew
/// install links a stable `bin/mars` to a versioned cellar, and `current_exe` resolves the
/// link, so its answer goes stale at the next upgrade. An absolute `argv[0]`, or the `PATH`
/// entry a bare name resolves to, stays unresolved; anything else is `current_exe`.
fn invoked_exe() -> Option<std::path::PathBuf> {
    let real = std::env::current_exe().ok()?;
    let argv0 = std::path::PathBuf::from(std::env::args_os().next()?);
    let invoked = if argv0.is_absolute() {
        Some(argv0)
    } else if argv0.components().count() == 1 {
        which::which(&argv0).ok().filter(|path| path.is_absolute())
    } else {
        None
    };
    invoked
        .filter(|path| std::fs::canonicalize(path).ok() == std::fs::canonicalize(&real).ok())
        .or(Some(real))
}
