//! An `[agents.<name>]` overlay's `models` line: edits to it, for `mars models alias --for` and
//! `mars agents set`, and the line printed from an agent's list, for `mars agents --as-config`.
//! Edits change the line as the file holds it; the config writer (`save.rs`) keeps everything
//! else in the file as it was, and refuses a line the loader would.

use std::path::{Path, PathBuf};

use mars_schema::agent::AgentProfile;
use mars_schema::config::AgentOverlay;
use mars_schema::model_policy::{MODELS_SPLICE, ModelEntry, ModelsItem};

use crate::build::policy::{ModelList, Role};
use crate::build::view::Row;
use crate::config::{EffectiveProjectConfig, ListLayer};
use crate::layout::Layout;
use crate::platform::home;

/// Whether putting the model in `role` changes the agent's list, given the role it already has
/// as the layers up to this file leave it (`None`: it is not in the list). A model already in the
/// list keeps its role unless `--first` or `--backup` asks for another.
pub fn needs_placement(role: Role, current: Option<Role>) -> bool {
    !current.is_some_and(|current| role == Role::OnRequest || current == role)
}

/// Puts `model` in the overlay's list. An overlay with no `models` line gets
/// `["...", model]` (`[model, "..."]` for the default), so the agent keeps the package's list; a
/// line the user owns (no `...`) is edited in place. `model` is left as it is: it applies before
/// `models`. A model already in the line moves, and keeps its `when` and settings.
///
/// `current` is the role the model already has, as in [`needs_placement`].
pub fn place_model(overlay: &mut AgentOverlay, model: &str, role: Role, current: Option<Role>) {
    let mut items = overlay.models.take().unwrap_or(vec![ModelsItem::Rest]);
    let mut entry = match items
        .iter()
        .position(|item| matches!(item, ModelsItem::Entry(entry) if entry.model == model))
    {
        Some(at) => match items.remove(at) {
            ModelsItem::Entry(entry) => entry,
            ModelsItem::Rest => unreachable!("position matched an entry"),
        },
        None => ModelEntry {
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

/// Sets the overlay's `models` line to `tokens` (a token `...` is the list below). Saving the
/// file refuses what the loader would: an empty line or entry, a model listed twice, two `...`.
pub fn set_models(overlay: &mut AgentOverlay, tokens: &[String]) {
    let items = tokens.iter().map(|token| match token.trim() {
        MODELS_SPLICE => ModelsItem::Rest,
        model => ModelsItem::Entry(ModelEntry {
            model: model.to_string(),
            ..ModelEntry::default()
        }),
    });
    overlay.models = Some(items.collect());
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

/// The config file `mars agents --as-config` prints a line for, lowest layer first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
pub enum ConfigFile {
    /// The user's `config.toml`, which every project reads beneath its own.
    User,
    /// The root's `mars.toml`, as `mars agents set` writes.
    Project,
    /// The root's `mars.local.toml`.
    Local,
}

impl ConfigFile {
    const ALL: [Self; 3] = [Self::User, Self::Project, Self::Local];

    /// The file as the config loader names it, so a `ListLayer.file` matches it.
    fn path(self, layout: &Layout) -> Option<PathBuf> {
        match self {
            Self::User => home::user_file("config.toml"),
            Self::Project => Some(layout.manifest()),
            Self::Local => Some(layout.local_config()),
        }
    }

    fn label(self, path: Option<&Path>) -> String {
        match (self, path) {
            (Self::User, Some(path)) => path.display().to_string(),
            (Self::User, None) => "config.toml".to_string(),
            (Self::Project, _) => crate::layout::CONFIG_FILE.to_string(),
            (Self::Local, _) => crate::layout::LOCAL_CONFIG_FILE.to_string(),
        }
    }
}

/// The agent's `[agents.<name>]` table with its model list as `file` sees it: the profile and
/// the model lines of `file` and the files below it, as one `models` line to put in place of
/// `file`'s. `rows` are the agent's rows as `mars agents` assessed them; a model that can't run
/// here keeps its entry, with the reason beside it, since the line is not per machine.
pub fn as_config(
    layout: &Layout,
    config: &EffectiveProjectConfig,
    file: ConfigFile,
    name: &str,
    profile: &AgentProfile,
    rows: &[Row],
) -> String {
    let paths = ConfigFile::ALL.map(|each| (each, each.path(layout)));
    let file_of = |layer: &ListLayer| {
        paths
            .iter()
            .find(|(_, path)| path.is_some() && *path == layer.file)
            .map(|(each, _)| *each)
    };
    let layers = config.list_layers(name);
    let below: Vec<ListLayer> = layers
        .iter()
        .filter(|layer| file_of(layer) < Some(file))
        .cloned()
        .collect();
    let own = layers.iter().find(|layer| file_of(layer) == Some(file));
    let items = ModelList::line_for(profile, &below, own);

    let label = |each: ConfigFile| {
        let path = paths
            .iter()
            .find(|(at, _)| *at == each)
            .and_then(|(_, path)| path.as_deref());
        each.label(path)
    };
    let mut out = String::new();
    let key = toml_key(name);
    let place = match own {
        Some(own) if own.model.is_some() && own.models.is_some() => {
            format!("put this in place of the models line of [agents.{key}]; keep its model line")
        }
        Some(own) if own.model.is_some() => {
            format!("add this models line to [agents.{key}]; keep its model line")
        }
        _ => format!("put this in place of the model and models lines of [agents.{key}]"),
    };
    out.push_str(&format!("# {}: {place}\n", label(file)));
    if !items.contains(&ModelsItem::Rest) {
        out.push_str(
            "# this line replaces the list below it whole: models the package adds later do not show up\n",
        );
    }
    for layer in layers.iter().filter(|layer| file_of(layer) > Some(file)) {
        if layer.model.is_some() || layer.models.is_some() {
            let above = file_of(layer).map_or_else(String::new, label);
            out.push_str(&format!("# {above} also edits this list\n"));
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
                ModelsItem::Rest => Some(
                    "the rest of the list below, and what the package adds later; delete this line too when you delete a model"
                        .to_string(),
                ),
                ModelsItem::Entry(entry) => rows
                    .iter()
                    .find(|row| row.model == entry.model && !row.runs)
                    .map(|row| {
                        let why = row.reason.as_ref().map_or("", |reason| reason.message.as_str());
                        format!("can't run here: {why}")
                    }),
            };
            (format!("{value},"), comment)
        })
        .collect();
    let width = rendered
        .iter()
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
    out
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
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
