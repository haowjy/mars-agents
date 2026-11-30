//! The config file `mars models alias` and `mars agents set` edit: the root's `mars.toml`, or
//! the user's `config.toml`, which every project reads beneath its own.

use std::path::PathBuf;

use indexmap::IndexMap;

use super::{AgentOverlay, Config, ListLayer, LocalConfig};
use crate::error::{ConfigError, MarsError};
use crate::layout::Layout;
use crate::models::ModelAlias;
use crate::platform::home;

pub enum OverlayFile {
    Manifest(Box<Config>),
    UserConfig {
        path: PathBuf,
        local: Box<LocalConfig>,
    },
}

impl OverlayFile {
    pub fn open(layout: &Layout, user_config: bool) -> Result<Self, MarsError> {
        if !user_config {
            return Ok(Self::Manifest(Box::new(super::load(layout)?)));
        }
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
        Ok(Self::UserConfig {
            path,
            local: Box::new(local),
        })
    }

    pub fn models(&mut self) -> &mut IndexMap<String, ModelAlias> {
        match self {
            Self::Manifest(config) => &mut config.models,
            Self::UserConfig { local, .. } => &mut local.models,
        }
    }

    pub fn agents(&mut self) -> &mut IndexMap<String, AgentOverlay> {
        match self {
            Self::Manifest(config) => &mut config.agents,
            Self::UserConfig { local, .. } => &mut local.agents,
        }
    }

    pub fn catalog_providers(&mut self) -> &mut Option<Vec<String>> {
        match self {
            Self::Manifest(config) => &mut config.settings.catalog_providers,
            Self::UserConfig { local, .. } => &mut local.settings.catalog_providers,
        }
    }

    /// The file this edits.
    pub fn path(&self, layout: &Layout) -> PathBuf {
        match self {
            Self::Manifest(_) => layout.manifest(),
            Self::UserConfig { path, .. } => path.clone(),
        }
    }

    /// What the layers up to and including this file say about `agent`: their model lines and
    /// the `default_model` in force there. Whatever lies above this file is left out, since the
    /// edit is judged by the list it leaves for the layers above to build on.
    pub fn agent_through_here(
        &self,
        agent: &str,
    ) -> Result<(Vec<ListLayer>, Option<String>), MarsError> {
        let layer = |agents: &IndexMap<String, AgentOverlay>| {
            agents
                .get(agent)
                .and_then(|overlay| ListLayer::of(None, overlay))
        };
        match self {
            Self::UserConfig { local, .. } => Ok((
                layer(&local.agents).into_iter().collect(),
                local.settings.default_model.clone(),
            )),
            Self::Manifest(config) => {
                let user = super::load_user_config()?;
                let default_model = config.settings.default_model.clone().or(user
                    .local
                    .settings
                    .default_model
                    .clone());
                Ok((
                    layer(&user.local.agents)
                        .into_iter()
                        .chain(layer(&config.agents))
                        .collect(),
                    default_model,
                ))
            }
        }
    }

    /// States in `[settings] min_mars_version` the Mars the file now needs, when the keys it
    /// uses ask for a newer one than it states, so the next sync does not warn about it.
    fn state_floor(&mut self) -> Result<(), MarsError> {
        let (table, stated) = match self {
            Self::Manifest(config) => (
                toml::Table::try_from(config.as_ref()),
                &mut config.settings.min_mars_version,
            ),
            Self::UserConfig { local, .. } => (
                toml::Table::try_from(local.as_ref()),
                &mut local.settings.min_mars_version,
            ),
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
        match self {
            Self::Manifest(config) => super::save(layout, config.as_ref()),
            Self::UserConfig { path, local } => {
                super::save::save_document(path, local.as_ref(), |text| {
                    super::parse_local(text, path, mars_schema::keys::Document::Consumer)
                })
            }
        }
    }
}
