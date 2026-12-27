/**
 * The dependency rules `check-layers.mjs` enforces. Each reads as "this part must not know about
 * that one"; the reasons are in `AGENTS.md`, `src/AGENTS.md` and `crates/mars-schema/AGENTS.md`.
 */

const HOST_IO_CRATES = [
  "cap-std",
  "clap",
  "dirs",
  "flate2",
  "libc",
  "tar",
  "tempfile",
  "ureq",
  "wait-timeout",
  "walkdir",
  "which",
  "windows-sys",
];

/** `never` holds for every dependency table; `neverShipped` leaves out `[dev-dependencies]`. */
export const CRATE_RULES = [
  {
    crate: "mars-schema",
    manifest: "crates/mars-schema/Cargo.toml",
    never: ["mars-agents", "mars-schema-wasm"],
    neverShipped: HOST_IO_CRATES,
  },
  {
    crate: "mars-schema-wasm",
    manifest: "crates/mars-schema-wasm/Cargo.toml",
    never: ["mars-agents"],
    neverShipped: [],
  },
];

/** Paths a crate's non-test code must not name. `except` lists what is safe below one of them. */
export const PURITY_RULES = [
  {
    crate: "mars-schema",
    root: "crates/mars-schema/src/lib.rs",
    forbidden: [
      "std::fs",
      "std::process",
      "std::net",
      "std::env",
      "std::thread",
      "tokio",
      "cap_std",
      "walkdir",
      "tempfile",
      "clap",
      "ureq",
      "libc",
      "windows_sys",
    ],
    // Address types parse text and open nothing.
    except: ["std::net::IpAddr", "std::net::Ipv4Addr", "std::net::Ipv6Addr"],
  },
];

export const MODULE_ROOT = "src/lib.rs";

/** Top-level modules of `src/lib.rs`, highest layer first. A module may use its own layer and below. */
export const MODULE_LAYERS = [
  { name: "command line", modules: ["cli"] },
  {
    // What one command produces from an installed tree, or shows about it.
    name: "products",
    modules: ["build", "curation", "hook_run", "validate"],
  },
  {
    // Orders the steps of a sync: read, resolve, compile, write, finalize.
    name: "sync",
    modules: ["home_project", "reader", "sync"],
  },
  {
    // Turns resolved items into target files, and decides which files Mars may touch.
    name: "compile and write targets",
    modules: ["compiler", "conflict_saves", "content", "model", "surface_ownership", "target_sync"],
  },
  {
    // Finds, fetches, prepares and stages the packages and local items a sync reads.
    name: "sources",
    modules: [
      "discover",
      "local_source",
      "package_prepare",
      "provided",
      "resolve",
      "source",
      "staging",
    ],
  },
  {
    // Config, the lock, and what is known about models, harnesses and their target folders.
    name: "project state and registries",
    modules: ["config", "harness", "layer", "lock", "models", "routing", "target"],
  },
  {
    name: "foundation",
    modules: [
      "diagnostic",
      "error",
      "fs",
      "hash",
      "layout",
      "platform",
      "plugin_metadata",
      "progress",
      "skill_source_name",
      "types",
    ],
  },
];

/**
 * Upward imports that were here before the rule: `"from -> to"` to the files that make them.
 * This list only shrinks. An entry whose import is gone fails the check until it is deleted.
 */
export const ALLOWED_UPWARD_IMPORTS = {
  "build -> cli": ["src/build/mod.rs", "src/build/view.rs"],
  "compiler -> build": ["src/compiler/mod.rs", "src/compiler/native_agents.rs"],
  "compiler -> sync": [
    "src/compiler/config_entries/file_hooks.rs",
    "src/compiler/config_entries/mod.rs",
    "src/compiler/config_entries/render.rs",
    "src/compiler/mod.rs",
    "src/compiler/native_agents.rs",
    "src/compiler/skills/kept_loadable.rs",
  ],
  "diagnostic -> compiler": ["src/diagnostic.rs"],
  "diagnostic -> layer": ["src/diagnostic.rs"],
  "diagnostic -> lock": ["src/diagnostic.rs"],
  "diagnostic -> models": ["src/diagnostic.rs"],
  "diagnostic -> provided": ["src/diagnostic.rs"],
  "diagnostic -> resolve": ["src/diagnostic.rs"],
  "discover -> compiler": ["src/discover/mod.rs"],
  "error -> routing": ["src/error.rs"],
  "fs -> sync": ["src/fs/ignore.rs"],
  "hash -> lock": ["src/hash/mod.rs"],
  "layer -> resolve": ["src/layer.rs"],
  "layout -> lock": ["src/layout.rs"],
  "local_source -> compiler": ["src/local_source.rs"],
  "local_source -> sync": ["src/local_source.rs"],
  "lock -> provided": ["src/lock/mod.rs"],
  "lock -> resolve": ["src/lock/mod.rs"],
  "lock -> sync": ["src/lock/mod.rs", "src/lock/targets.rs"],
  "lock -> target_sync": ["src/lock/mod.rs"],
  "model -> sync": ["src/model/mod.rs"],
  "models -> resolve": ["src/models/dependencies.rs"],
  "resolve -> compiler": ["src/resolve/select.rs"],
  "staging -> compiler": ["src/staging/publish.rs"],
  "target -> target_sync": ["src/target/mod.rs"],
  "target_sync -> sync": ["src/target_sync/classify.rs", "src/target_sync/mod.rs"],
};

/**
 * Modules in an import cycle inside one layer. A cycle across layers needs an upward import, so
 * the list above already holds those. This list only shrinks, the same way.
 */
export const ALLOWED_CYCLE_MEMBERS = [
  "compiler",
  "config",
  "diagnostic",
  "discover",
  "error",
  "fs",
  "harness",
  "hash",
  "layer",
  "layout",
  "local_source",
  "lock",
  "models",
  "package_prepare",
  "platform",
  "plugin_metadata",
  "reader",
  "resolve",
  "routing",
  "staging",
  "sync",
  "target",
  "target_sync",
  "types",
];
