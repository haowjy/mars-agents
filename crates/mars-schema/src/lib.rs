//! Pure schema vocabulary, parsing, validation, and editing for Mars packages.

/// The schema crate version, kept in lockstep with the Mars CLI.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod agent;
pub mod agent_overlay;
pub mod alias;
pub mod append_instructions;
pub mod check;
pub mod config;
pub mod config_layers;
pub mod dependency;
pub mod dialect;
pub mod discover;
mod dispatch;
pub mod field_catalog;
pub mod filter;
pub mod git_url;
pub mod harness;
pub mod harness_overrides;
pub mod hooks;
pub mod ignore;
pub mod inspect;
pub mod manifest;
pub mod normalize;
pub mod read;
pub mod resolve;
pub mod selection;
pub mod skill;
pub mod tree;

pub use harness::{HarnessId, Host};

pub mod claude;
pub mod frontmatter;
mod invocability;
pub mod item;
pub mod keys;
pub mod launch_bundle;
mod lift;
pub mod links;
pub mod markdown;

pub mod mcp;
pub(crate) mod mcp_parameter;
pub mod mcp_server;
pub mod mcp_servers;
pub mod provider;
pub mod tool_cover;
pub mod tool_names;
pub mod tool_natives;

pub mod tool_policy;
pub mod tool_project;
pub mod tool_rule_map;

pub mod model_list;
pub mod model_policy;
pub mod model_rules;
pub mod models;
pub mod name_list;
pub mod names;
pub mod network;
pub mod ordered;
pub mod permission_set;

pub mod diagnostic;
pub mod disabled_models;
pub mod edit;
pub mod effective_tools;
pub mod effort;
pub mod package;
pub mod package_tools;
pub mod plugin_metadata;
pub mod prepare;
pub mod retired;
mod set_aside;
pub mod skill_graph;
pub mod skill_overlay;
pub mod toml_patch;
pub mod version;
pub mod visibility;
