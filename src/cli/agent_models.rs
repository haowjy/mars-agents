//! An `[agents.<name>]` overlay's `models` line: edits to it, for `mars models alias --for` and
//! `mars agents set`, and the line printed from an agent's list, for `mars agents --as-config`.
//! Edits change the line as the file holds it; the config writer (`save.rs`) keeps everything
//! else in the file as it was, and refuses a line the loader would.

use std::path::Path;

use mars_schema::agent::AgentProfile;
use mars_schema::config::AgentOverlay;
use mars_schema::model_policy::{MODELS_SPLICE, ModelEntry, ModelsItem};

use crate::build::policy::{ModelList, Role};
use crate::build::view::AgentViews;
use crate::config::{ConfigFile, EffectiveProjectConfig};
use crate::error::MarsError;
use crate::layout::{Layout, RootKind};

/// Whether putting the model in `role` changes the agent's list, given the role it already has
/// as the layers up to this file leave it (`None`: it is not in the list). A model already in the
/// list keeps its role unless `--first` or `--backup` asks for another.
pub fn needs_placement(role: Role, current: Option<Role>) -> bool {
    !current.is_some_and(|current| role == Role::OnRequest || current == role)
}

/// Puts `model` in the overlay's list. An overlay with no `models` line gets
/// `["...", model]` (`[model, "..."]` for the default), so the agent keeps the package's list; a
/// line the user owns (no `...`) is edited in place. `model` is left as it is: it applies before
/// `models`. A model already in the line moves, and keeps its `when` and settings; one the line
/// drops is asked for by name, so its drop goes.
///
/// `current` is the role the model already has, as in [`needs_placement`].
pub fn place_model(overlay: &mut AgentOverlay, model: &str, role: Role, current: Option<Role>) {
    let mut items = overlay.models.take().unwrap_or(vec![ModelsItem::Rest]);
    let named = items.iter().position(|item| item.model() == Some(model));
    let mut entry = match named.map(|at| items.remove(at)) {
        Some(ModelsItem::Entry(entry)) => entry,
        _ => ModelEntry {
            model: model.to_string(),
            ..ModelEntry::default()
        },
    };
    // A bare entry keeps the `no-fallback` the layer below set, so a backup that the list holds
    // as on-request says so.
    entry.no_fallback = match role {
        Role::OnRequest => Some(true),
        Role::Backup if current == Some(Role::OnRequest) => Some(false),
        Role::Backup | Role::Default => None,
    };
    match role {
        Role::Default => items.insert(0, ModelsItem::Entry(entry)),
        Role::OnRequest | Role::Backup => items.push(ModelsItem::Entry(entry)),
    }
    overlay.models = Some(items);
}

/// Sets the overlay's `models` line to `tokens` (a token `...` is the list below), and returns
/// the drops it keeps. A token can't say drop, so when `tokens` keep `...`, the line's drops of
/// models they don't name stay; a line with no `...` has nothing to drop from. Saving the file refuses what the loader would: an empty line or entry, a model
/// listed twice, two `...`.
pub fn set_models(overlay: &mut AgentOverlay, tokens: &[String]) -> Vec<String> {
    let existing: std::collections::HashMap<String, ModelEntry> = overlay
        .models
        .iter()
        .flatten()
        .filter_map(|item| {
            item.entry()
                .map(|entry| (entry.model.clone(), entry.clone()))
        })
        .collect();
    let mut items: Vec<ModelsItem> = tokens
        .iter()
        .map(|token| match token.trim() {
            MODELS_SPLICE => ModelsItem::Rest,
            model => {
                let entry = existing.get(model).cloned().unwrap_or_else(|| ModelEntry {
                    model: model.to_string(),
                    ..ModelEntry::default()
                });
                ModelsItem::Entry(entry)
            }
        })
        .collect();
    // Promoting an on-request entry to the first slot makes it the default; clear `no-fallback`
    // so the saved line passes `models.default-no-fallback`.
    if let Some(ModelsItem::Entry(first)) = items.first_mut()
        && first.no_fallback == Some(true)
    {
        first.no_fallback = None;
    }
    let follows = items.contains(&ModelsItem::Rest);
    let kept: Vec<String> = (overlay.models.iter().flatten())
        .filter(|_| follows)
        .filter_map(|item| match item {
            ModelsItem::Drop(model) if !items.iter().any(|item| item.model() == Some(model)) => {
                Some(model.clone())
            }
            _ => None,
        })
        .collect();
    let at = (items.iter().position(|item| *item == ModelsItem::Rest)).unwrap_or(items.len());
    items.splice(at..at, kept.iter().cloned().map(ModelsItem::Drop));
    overlay.models = Some(items);
    kept
}

/// What the line's entries set beside the model's name, by model, as the file spells it.
pub fn entry_settings(overlay: &AgentOverlay) -> Vec<(String, toml::Table)> {
    (overlay.models.iter().flatten())
        .filter_map(ModelsItem::entry)
        .filter_map(|entry| match toml::Value::try_from(entry) {
            // An entry that sets nothing is a plain name.
            Ok(toml::Value::Table(mut settings)) => {
                settings.remove("model");
                Some((entry.model.clone(), settings))
            }
            _ => None,
        })
        .collect()
}

/// The agent's `[agents.<name>]` table with its model list as `file` sees it: the profile and
/// the model lines of `file` and the files below it, as one `models` line to put in place of
/// `file`'s. The list is assessed as `file` sees it, so a model a higher file dropped still gets
/// its note: one that can't run here keeps its entry, with the reason beside it, since the line
/// is not per machine.
pub(crate) fn as_config(
    views: &mut AgentViews<'_>,
    layout: &Layout,
    config: &EffectiveProjectConfig,
    file: ConfigFile,
    name: &str,
    profile: &AgentProfile,
    source_path: &Path,
) -> Result<String, MarsError> {
    let layers = config.list_layers(name);
    let through = &layers[..layers.partition_point(|layer| layer.tier <= file)];
    let (below, own) = match through.split_last() {
        Some((last, rest)) if last.tier == file => (rest, Some(last)),
        _ => (through, None),
    };
    let items = ModelList::line_for(profile, below, own);
    let seen = ModelList::build(profile, through, None);
    let assessed = views.assess(name, profile, &seen, source_path, false)?;
    let rows = || assessed.models.iter().chain(&assessed.disabled);

    let label = |each: ConfigFile| match (each, layout.kind(), config.file(each)) {
        (ConfigFile::User, _, Some(path)) | (_, RootKind::User, Some(path)) => {
            path.display().to_string()
        }
        (ConfigFile::User, _, _) => "config.toml".to_string(),
        (ConfigFile::Project, _, _) => crate::layout::CONFIG_FILE.to_string(),
        (ConfigFile::Local, _, _) => crate::layout::LOCAL_CONFIG_FILE.to_string(),
    };
    let mut out = String::new();
    let key = toml_key(name);
    let replaces = !items.contains(&ModelsItem::Rest);
    let (model, models) = own.map_or((false, false), |own| {
        (own.model.is_some(), own.models.is_some())
    });
    let place = match (model, models) {
        (true, true) => {
            format!("put this in place of the model and models lines of [agents.{key}]")
        }
        (true, false) => format!("put this in place of the model line of [agents.{key}]"),
        (false, true) => format!("put this in place of the models line of [agents.{key}]"),
        (false, false) => format!("add this models line to [agents.{key}]"),
    };
    out.push_str(&format!("# {}: {place}\n", label(file)));
    if replaces {
        out.push_str(
            "# this line replaces the list below it: models the package adds later won't show up\n",
        );
    }
    for layer in layers.iter().filter(|layer| layer.tier > file) {
        if layer.model.is_some() || layer.models.is_some() {
            out.push_str(&format!("# {} also edits this list\n", label(layer.tier)));
        }
    }
    out.push_str(&format!("[agents.{key}]\nmodels = [\n"));
    let rendered: Vec<(String, Option<String>)> = items
        .iter()
        .map(|item| {
            let mut value = String::new();
            serde::Serialize::serialize(item, toml::ser::ValueSerializer::new(&mut value))
                .expect("a models item is a TOML value");
            let comment = match item {
                ModelsItem::Rest => Some("what the package adds later".to_string()),
                ModelsItem::Drop(_) => None,
                // The profile can name a model by alias and by model ID: the line's one entry
                // can't run only when neither does.
                ModelsItem::Entry(entry) => {
                    let named = || rows().filter(|row| row.model == entry.model);
                    let failed = (!named().any(|row| row.runs)).then(|| named().next());
                    failed.flatten().map(|row| {
                        let why = row
                            .reason
                            .as_ref()
                            .map_or("", |reason| reason.message.as_str());
                        format!("can't run here: {why}")
                    })
                }
            };
            (format!("{value},"), comment)
        })
        .collect();
    let width = rendered
        .iter()
        .filter(|(_, comment)| comment.is_some())
        .map(|(value, _)| value.len())
        .max()
        .unwrap_or(0);
    for (value, comment) in rendered {
        let line = match comment {
            Some(comment) => format!("  {value:<width$}  # {}", one_line(&comment)),
            None => format!("  {value}"),
        };
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.push_str("]\n");
    Ok(out)
}

/// A bare key when TOML takes one, else a quoted one.
fn toml_key(name: &str) -> String {
    let bare = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if bare {
        name.to_string()
    } else {
        toml::Value::String(name.to_string()).to_string()
    }
}

/// A comment ends at the line's end, so a reason with a newline would break the TOML.
pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(overlay: &AgentOverlay) -> Vec<String> {
        overlay
            .models
            .iter()
            .flatten()
            .map(|item| match item {
                ModelsItem::Rest => MODELS_SPLICE.to_string(),
                ModelsItem::Entry(entry) if entry.no_fallback == Some(true) => {
                    format!("{}!", entry.model)
                }
                ModelsItem::Entry(entry) => entry.model.clone(),
                ModelsItem::Drop(model) => format!("-{model}"),
            })
            .collect()
    }

    #[test]
    fn on_request_goes_after_the_package_list() {
        let mut overlay = AgentOverlay::default();
        place_model(&mut overlay, "qwen", Role::OnRequest, None);
        assert_eq!(names(&overlay), ["...", "qwen!"]);
    }

    #[test]
    fn backup_and_first_around_the_package_list() {
        let mut overlay = AgentOverlay::default();
        place_model(&mut overlay, "qwen", Role::Backup, None);
        assert_eq!(names(&overlay), ["...", "qwen"]);
        place_model(&mut overlay, "glm", Role::Default, None);
        assert_eq!(names(&overlay), ["glm", "...", "qwen"]);
    }

    #[test]
    fn a_line_the_user_owns_is_edited_in_place() {
        let mut overlay = AgentOverlay::default();
        set_models(&mut overlay, &["a".into(), "b".into()]);
        place_model(&mut overlay, "qwen", Role::OnRequest, None);
        assert_eq!(names(&overlay), ["a", "b", "qwen!"]);
        place_model(&mut overlay, "qwen", Role::Default, Some(Role::OnRequest));
        assert_eq!(names(&overlay), ["qwen", "a", "b"]);
        place_model(&mut overlay, "a", Role::Backup, Some(Role::Default));
        assert_eq!(names(&overlay), ["qwen", "b", "a"]);
    }

    #[test]
    fn drops_survive_edits_unless_the_model_is_asked_for() {
        let mut overlay = AgentOverlay {
            models: Some(vec![
                ModelsItem::Drop("neon".into()),
                ModelsItem::Rest,
                ModelsItem::Drop("x".into()),
            ]),
            ..AgentOverlay::default()
        };
        place_model(&mut overlay, "qwen", Role::Backup, None);
        assert_eq!(names(&overlay), ["-neon", "...", "-x", "qwen"]);
        // `--first neon` asks for the dropped model by name: its drop goes.
        place_model(&mut overlay, "neon", Role::Default, None);
        assert_eq!(names(&overlay), ["neon", "...", "-x", "qwen"]);
        // `set` keeps the drops its tokens don't name while they keep `...`, else none.
        let kept = set_models(&mut overlay, &["a".into(), "...".into()]);
        assert_eq!(
            (kept, names(&overlay)),
            (
                vec!["x".to_string()],
                ["a", "-x", "..."].map(String::from).to_vec()
            )
        );
        let kept = set_models(&mut overlay, &["x".into(), "...".into()]);
        assert_eq!(
            (kept.len(), names(&overlay)),
            (0, vec!["x".to_string(), "...".to_string()])
        );
        overlay.models = Some(vec![ModelsItem::Drop("x".into()), ModelsItem::Rest]);
        assert!(set_models(&mut overlay, &["a".into()]).is_empty());
        assert_eq!(names(&overlay), ["a"]);
    }

    #[test]
    fn a_model_the_list_has_keeps_its_role_unless_asked() {
        let mut overlay = AgentOverlay::default();
        assert!(!needs_placement(Role::OnRequest, Some(Role::Default)));
        assert!(!needs_placement(Role::OnRequest, Some(Role::Backup)));
        assert!(!needs_placement(Role::Backup, Some(Role::Backup)));
        assert!(needs_placement(Role::Backup, Some(Role::Default)));
        // `--backup` on an on-request entry of a layer below turns the flag off.
        place_model(&mut overlay, "x", Role::Backup, Some(Role::OnRequest));
        let Some(ModelsItem::Entry(entry)) = overlay.models.as_ref().and_then(|m| m.get(1)) else {
            panic!("an entry")
        };
        assert_eq!(entry.no_fallback, Some(false));
    }

    #[test]
    fn a_placed_model_keeps_its_when() {
        let mut overlay = AgentOverlay {
            models: Some(vec![
                ModelsItem::Rest,
                ModelsItem::Entry(ModelEntry {
                    model: "qwen".into(),
                    when: Some("cheap bulk reads".into()),
                    ..ModelEntry::default()
                }),
            ]),
            ..AgentOverlay::default()
        };
        place_model(&mut overlay, "qwen", Role::Default, Some(Role::Backup));
        let Some(ModelsItem::Entry(entry)) = overlay.models.as_ref().and_then(|m| m.first()) else {
            panic!("an entry")
        };
        assert_eq!(entry.when.as_deref(), Some("cheap bulk reads"));
    }
}
