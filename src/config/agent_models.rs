//! Edits to an `[agents.<name>]` overlay's `models` line, for `mars models alias --for` and
//! `mars agents set`. They change the line as the file holds it; the config writer
//! (`save.rs`) keeps everything else in the file as it was.

use mars_schema::config::AgentOverlay;
use mars_schema::model_policy::{MODELS_SPLICE, ModelEntry, ModelsItem};

use crate::error::{ConfigError, MarsError};

/// Where `--for` puts a model in an agent's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// After the rest, used only when asked for: `{ model = "x", no-fallback = true }`.
    OnRequest,
    /// After the rest, tried when the models before it cannot run.
    Backup,
    /// The agent's default.
    First,
}

impl Placement {
    pub fn label(self) -> &'static str {
        match self {
            Self::OnRequest => "on-request",
            Self::Backup => "backup",
            Self::First => "default",
        }
    }
}

/// Whether `placement` changes the agent's list, given the role the model already has in it as
/// the layers up to this file leave it (`None`: it is not in the list). A model already in the
/// list keeps its role unless `--first` or `--backup` asks for another.
pub fn needs_placement(placement: Placement, current: Option<Placement>) -> bool {
    !current.is_some_and(|current| placement == Placement::OnRequest || current == placement)
}

/// Puts `model` in the overlay's list. An overlay with no `models` line gets
/// `["...", model]` (`[model, "..."]` for the default), so the agent keeps the package's list; a
/// line the user owns (no `...`) is edited in place. `model` is left as it is: it applies before
/// `models`. A model already in the line moves, and keeps its `when` and settings.
///
/// `current` is the role the model already has, as in [`needs_placement`].
pub fn place_model(
    overlay: &mut AgentOverlay,
    model: &str,
    placement: Placement,
    current: Option<Placement>,
) {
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
    entry.no_fallback = match placement {
        Placement::OnRequest => Some(true),
        Placement::Backup if current == Some(Placement::OnRequest) => Some(false),
        Placement::Backup | Placement::First => None,
    };
    match placement {
        Placement::First => items.insert(0, ModelsItem::Entry(entry)),
        Placement::OnRequest | Placement::Backup => items.push(ModelsItem::Entry(entry)),
    }
    overlay.models = Some(items);
}

/// Sets the overlay's `models` line to `tokens` (a token `...` is the list below).
pub fn set_models(overlay: &mut AgentOverlay, tokens: &[String]) -> Result<(), MarsError> {
    let invalid = |message: &str| {
        MarsError::Config(ConfigError::Invalid {
            message: message.to_string(),
        })
    };
    let items: Vec<ModelsItem> = tokens
        .iter()
        .map(|token| token.trim())
        .map(|token| {
            if token.is_empty() {
                Err(invalid("`--models` has an empty entry"))
            } else if token == MODELS_SPLICE {
                Ok(ModelsItem::Rest)
            } else {
                Ok(entry_item(token))
            }
        })
        .collect::<Result<_, _>>()?;
    if items.is_empty() {
        return Err(invalid("`--models` needs at least one model"));
    }
    let mut seen = std::collections::HashSet::new();
    for item in &items {
        if let ModelsItem::Entry(entry) = item
            && !seen.insert(entry.model.as_str())
        {
            return Err(invalid(&format!(
                "`--models` lists `{}` twice",
                entry.model
            )));
        }
    }
    if items
        .iter()
        .filter(|item| matches!(item, ModelsItem::Rest))
        .count()
        > 1
    {
        return Err(invalid("`...` may appear once in `--models`"));
    }
    overlay.models = Some(items);
    Ok(())
}

fn entry_item(model: &str) -> ModelsItem {
    ModelsItem::Entry(ModelEntry {
        model: model.to_string(),
        ..ModelEntry::default()
    })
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
        place_model(&mut overlay, "qwen", Placement::OnRequest, None);
        assert_eq!(names(&overlay), ["...", "qwen!"]);
    }

    #[test]
    fn backup_and_first_around_the_package_list() {
        let mut overlay = AgentOverlay::default();
        place_model(&mut overlay, "qwen", Placement::Backup, None);
        assert_eq!(names(&overlay), ["...", "qwen"]);
        place_model(&mut overlay, "glm", Placement::First, None);
        assert_eq!(names(&overlay), ["glm", "...", "qwen"]);
    }

    #[test]
    fn a_line_the_user_owns_is_edited_in_place() {
        let mut overlay = AgentOverlay::default();
        set_models(&mut overlay, &["a".into(), "b".into()]).unwrap();
        place_model(&mut overlay, "qwen", Placement::OnRequest, None);
        assert_eq!(names(&overlay), ["a", "b", "qwen!"]);
        place_model(
            &mut overlay,
            "qwen",
            Placement::First,
            Some(Placement::OnRequest),
        );
        assert_eq!(names(&overlay), ["qwen", "a", "b"]);
        place_model(&mut overlay, "a", Placement::Backup, Some(Placement::First));
        assert_eq!(names(&overlay), ["qwen", "b", "a"]);
    }

    #[test]
    fn a_model_the_list_has_keeps_its_role_unless_asked() {
        let mut overlay = AgentOverlay::default();
        assert!(!needs_placement(
            Placement::OnRequest,
            Some(Placement::First)
        ));
        assert!(!needs_placement(
            Placement::OnRequest,
            Some(Placement::Backup)
        ));
        assert!(!needs_placement(Placement::Backup, Some(Placement::Backup)));
        assert!(needs_placement(Placement::Backup, Some(Placement::First)));
        // `--backup` on an on-request entry of a layer below turns the flag off.
        place_model(
            &mut overlay,
            "x",
            Placement::Backup,
            Some(Placement::OnRequest),
        );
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
        place_model(
            &mut overlay,
            "qwen",
            Placement::First,
            Some(Placement::Backup),
        );
        let Some(ModelsItem::Entry(entry)) = overlay.models.as_ref().and_then(|m| m.first()) else {
            panic!("an entry")
        };
        assert_eq!(entry.when.as_deref(), Some("cheap bulk reads"));
    }

    #[test]
    fn set_models_refuses_what_the_loader_would() {
        let mut overlay = AgentOverlay::default();
        assert!(set_models(&mut overlay, &[]).is_err());
        assert!(set_models(&mut overlay, &["a".into(), " ".into()]).is_err());
        assert!(set_models(&mut overlay, &["...".into(), "a".into(), "...".into()]).is_err());
    }
}
