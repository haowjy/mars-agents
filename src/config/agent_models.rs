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

/// Puts `model` in the overlay's list. An overlay with no `models` line gets
/// `["...", model]` (`[model, "..."]` for the default), so the agent keeps the package's list; a
/// line the user owns (no `...`) is edited in place. `model` is left as it is: it applies before
/// `models`. A model already in the line moves, and keeps its `when` and settings. One that is
/// already the overlay's default stays the default.
pub fn place_model(overlay: &mut AgentOverlay, model: &str, placement: Placement) {
    let first = overlay.models.iter().flatten().next();
    if overlay.model.as_deref() == Some(model)
        || matches!(first, Some(ModelsItem::Entry(entry)) if entry.model == model)
    {
        return;
    }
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
    entry.no_fallback = (placement == Placement::OnRequest).then_some(true);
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
        place_model(&mut overlay, "qwen", Placement::OnRequest);
        assert_eq!(names(&overlay), ["...", "qwen!"]);
    }

    #[test]
    fn backup_and_first_around_the_package_list() {
        let mut overlay = AgentOverlay::default();
        place_model(&mut overlay, "qwen", Placement::Backup);
        assert_eq!(names(&overlay), ["...", "qwen"]);
        place_model(&mut overlay, "glm", Placement::First);
        assert_eq!(names(&overlay), ["glm", "...", "qwen"]);
    }

    #[test]
    fn a_line_the_user_owns_is_edited_in_place() {
        let mut overlay = AgentOverlay::default();
        set_models(&mut overlay, &["a".into(), "b".into()]).unwrap();
        place_model(&mut overlay, "qwen", Placement::OnRequest);
        assert_eq!(names(&overlay), ["a", "b", "qwen!"]);
        place_model(&mut overlay, "qwen", Placement::First);
        assert_eq!(names(&overlay), ["qwen", "a", "b"]);
        place_model(&mut overlay, "a", Placement::Backup);
        assert_eq!(names(&overlay), ["qwen", "b", "a"]);
    }

    #[test]
    fn a_model_line_stays_beside_the_edited_list() {
        let mut overlay = AgentOverlay {
            model: Some("fast".into()),
            ..AgentOverlay::default()
        };
        place_model(&mut overlay, "qwen", Placement::OnRequest);
        assert_eq!(overlay.model.as_deref(), Some("fast"));
        assert_eq!(names(&overlay), ["...", "qwen!"]);
        // The overlay's default is not demoted.
        place_model(&mut overlay, "fast", Placement::OnRequest);
        assert_eq!(names(&overlay), ["...", "qwen!"]);
    }

    #[test]
    fn a_default_entry_is_not_demoted() {
        let mut overlay = AgentOverlay::default();
        set_models(&mut overlay, &["x".into()]).unwrap();
        place_model(&mut overlay, "x", Placement::OnRequest);
        assert_eq!(names(&overlay), ["x"]);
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
        place_model(&mut overlay, "qwen", Placement::OnRequest);
        let Some(ModelsItem::Entry(entry)) = overlay.models.as_ref().and_then(|m| m.get(1)) else {
            panic!("an entry")
        };
        assert_eq!(entry.when.as_deref(), Some("cheap bulk reads"));
        assert_eq!(entry.no_fallback, Some(true));
    }

    #[test]
    fn set_models_refuses_what_the_loader_would() {
        let mut overlay = AgentOverlay::default();
        assert!(set_models(&mut overlay, &[]).is_err());
        assert!(set_models(&mut overlay, &["a".into(), " ".into()]).is_err());
        assert!(set_models(&mut overlay, &["...".into(), "a".into(), "...".into()]).is_err());
    }
}
