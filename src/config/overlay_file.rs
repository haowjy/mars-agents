//! The config file `mars models alias` and `mars agents set` edit: the root's `mars.toml`, or
//! the user's `config.toml`, which every project reads beneath its own.

use std::path::PathBuf;

use indexmap::IndexMap;

use super::{AgentOverlay, Config, LocalConfig};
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

    pub fn save(&self, layout: &Layout) -> Result<(), MarsError> {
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
