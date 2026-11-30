//! The config file `mars models alias` and `mars agents set` edit: the root's `mars.toml`, or
//! the user's `config.toml`, which every project reads beneath its own.

use std::path::PathBuf;

use indexmap::IndexMap;

use super::layering::{fold, stack};
use super::{AgentOverlay, Config, EffectiveProjectConfig, LocalConfig, UserConfig};
use crate::error::{ConfigError, MarsError};
use crate::layout::Layout;
use crate::models::ModelAlias;
use crate::platform::home;

/// The config file `mars models alias` or `mars agents set` edits, held with the other layers
/// it composes with, so the edit is judged on the stack a launch reads.
pub struct OverlayFile {
    /// Edits the user's `config.toml` (index 0 of the stack) instead of `mars.toml` (index 1).
    user_config: bool,
    root: Option<PathBuf>,
    config: Config,
    local: LocalConfig,
    user: UserConfig,
}

impl OverlayFile {
    pub fn open(layout: &Layout, user_config: bool) -> Result<Self, MarsError> {
        let project = super::load_config_with_local(layout);
        let (project, root) = match project {
            Ok(project) => (project, Some(layout.root().to_path_buf())),
            // The user's file is editable anywhere; outside a project it is the only layer.
            Err(MarsError::Config(ConfigError::NotFound { .. })) if user_config => {
                ((Config::default(), LocalConfig::default()), None)
            }
            Err(error) => return Err(error),
        };
        let (config, local) = project;
        let user = if user_config {
            let path = home::user_file("config.toml").ok_or_else(|| {
                MarsError::Config(ConfigError::Invalid {
                    message: format!(
                        "cannot find the user config: the home directory is not an absolute path; set {}",
                        home::HOME_VARIABLE
                    ),
                })
            })?;
            // Read whole, `targets` and overrides included: saving only changes what differs, and
            // a key left out here would be deleted from the file.
            let local = match std::fs::read_to_string(&path) {
                Ok(content) => {
                    super::parse_local(&content, &path, mars_schema::keys::Document::Consumer)?
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => LocalConfig::default(),
                Err(e) => return Err(super::read_error(&path, e)),
            };
            UserConfig { path, local }
        } else {
            super::load_user_config()?
        };
        Ok(Self {
            user_config,
            root,
            config,
            local,
            user,
        })
    }

    pub fn models(&mut self) -> &mut IndexMap<String, ModelAlias> {
        if self.user_config {
            &mut self.user.local.models
        } else {
            &mut self.config.models
        }
    }

    pub fn agents(&mut self) -> &mut IndexMap<String, AgentOverlay> {
        if self.user_config {
            &mut self.user.local.agents
        } else {
            &mut self.config.agents
        }
    }

    /// The file this edits.
    pub fn path(&self, layout: &Layout) -> PathBuf {
        if self.user_config {
            self.user.path.clone()
        } else {
            layout.manifest()
        }
    }

    fn index(&self) -> usize {
        usize::from(!self.user_config)
    }

    /// The stack as it stands with the edit in it: what a launch composes after saving.
    pub fn composed(&self) -> EffectiveProjectConfig {
        fold(&stack(
            &self.config,
            &self.local,
            &self.user,
            self.root.as_deref(),
        ))
    }

    /// What the layers up to and including this file say, leaving out whatever lies above it:
    /// an edit to the lists is judged by the list it leaves for the layers above to build on.
    pub fn composed_through_here(&self) -> EffectiveProjectConfig {
        let layers = stack(&self.config, &self.local, &self.user, self.root.as_deref());
        fold(&layers[..=self.index()])
    }

    /// The file above this one that defines `alias` with its own routing, so it wins over what
    /// this file says.
    pub fn alias_shadowed_by(&self, alias: &str) -> Option<PathBuf> {
        let layers = stack(&self.config, &self.local, &self.user, self.root.as_deref());
        layers[self.index() + 1..]
            .iter()
            .rev()
            .find(|layer| {
                layer
                    .models
                    .get(alias)
                    .is_some_and(|entry| !matches!(entry.spec, crate::models::ModelSpec::Inherit))
            })
            .and_then(|layer| layer.file.clone())
    }

    /// States in `[settings] min_mars_version` the Mars the file now needs, when the keys it
    /// uses ask for a newer one than it states, so the next sync does not warn about it.
    fn state_floor(&mut self) -> Result<(), MarsError> {
        let (table, stated) = if self.user_config {
            (
                toml::Table::try_from(&self.user.local),
                &mut self.user.local.settings.min_mars_version,
            )
        } else {
            (
                toml::Table::try_from(&self.config),
                &mut self.config.settings.min_mars_version,
            )
        };
        let table = table.map_err(|e| {
            MarsError::Config(ConfigError::Invalid {
                message: format!("failed to serialize config: {e}"),
            })
        })?;
        let used = mars_schema::keys::used(&table, mars_schema::keys::Document::Consumer);
        let Some(floor) = mars_schema::keys::floor(used)
            .filter(|floor| floor.since > mars_schema::keys::MIN_MARS_VERSION_SINCE)
        else {
            return Ok(());
        };
        if !mars_schema::package::requirement_has_floor(stated.as_deref(), &floor.since.version()) {
            *stated = Some(floor.since.to_string());
        }
        Ok(())
    }

    pub fn save(&mut self, layout: &Layout) -> Result<(), MarsError> {
        self.state_floor()?;
        if self.user_config {
            let path = &self.user.path;
            super::save::save_document(path, &self.user.local, |text| {
                super::parse_local(text, path, mars_schema::keys::Document::Consumer)
            })
        } else {
            super::save(layout, &self.config)
        }
    }
}
