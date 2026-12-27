//! The dependency rules `cargo xtask check-layers` enforces. Each reads as "this part must not know
//! about that one"; the reasons are in `AGENTS.md`, `src/AGENTS.md` and
//! `crates/mars-schema/AGENTS.md`.

/// `never` holds for every dependency table; `never_shipped` leaves out `[dev-dependencies]`.
pub struct CrateRule {
    pub name: &'static str,
    pub manifest: &'static str,
    pub never: &'static [&'static str],
    pub never_shipped: &'static [&'static str],
}

/// Paths a crate's non-test code must not name. `except` lists what is safe below one of them.
pub struct PurityRule {
    pub name: &'static str,
    pub root: &'static str,
    pub forbidden: &'static [&'static str],
    pub except: &'static [&'static str],
}

/// What `check_modules` holds a crate's top-level modules to.
pub struct ModuleRules<'a> {
    /// Highest layer first. A module may use its own layer and below.
    pub layers: &'a [&'a [&'a str]],
    pub allowed_upward: &'a [(&'a str, &'a [&'a str])],
    pub allowed_cycles: &'a [&'a str],
}

const HOST_IO_CRATES: &[&str] = &[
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

pub const CRATE_RULES: &[CrateRule] = &[
    CrateRule {
        name: "mars-schema",
        manifest: "crates/mars-schema/Cargo.toml",
        never: &["mars-agents", "mars-schema-wasm", "xtask"],
        never_shipped: HOST_IO_CRATES,
    },
    CrateRule {
        name: "mars-schema-wasm",
        manifest: "crates/mars-schema-wasm/Cargo.toml",
        never: &["mars-agents", "xtask"],
        never_shipped: &[],
    },
];

pub const PURITY_RULES: &[PurityRule] = &[PurityRule {
    name: "mars-schema",
    root: "crates/mars-schema/src/lib.rs",
    forbidden: &[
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
    except: &[
        "std::net::IpAddr",
        "std::net::Ipv4Addr",
        "std::net::Ipv6Addr",
    ],
}];

pub const MODULE_ROOT: &str = "src/lib.rs";

pub const MODULE_RULES: ModuleRules = ModuleRules {
    layers: MODULE_LAYERS,
    allowed_upward: ALLOWED_UPWARD_IMPORTS,
    allowed_cycles: ALLOWED_CYCLE_MEMBERS,
};

/// Top-level modules of `src/lib.rs`, highest layer first.
const MODULE_LAYERS: &[&[&str]] = &[
    // Command line
    &["cli"],
    // Products: What one command produces from an installed tree, or shows about it.
    &["build", "curation", "hook_run", "validate"],
    // Sync: Orders the steps of a sync: read, resolve, compile, write, finalize.
    &["home_project", "reader", "sync"],
    // Compile and write targets: Turns resolved items into target files, and decides which
    // files Mars may touch.
    &[
        "compiler",
        "conflict_saves",
        "content",
        "model",
        "surface_ownership",
        "target_sync",
    ],
    // Sources: Finds, fetches, prepares and stages the packages and local items a sync reads.
    &[
        "discover",
        "local_source",
        "package_prepare",
        "provided",
        "resolve",
        "source",
        "staging",
    ],
    // Project state and registries: Config, the lock, and what is known about models,
    // harnesses and their target folders.
    &[
        "config", "harness", "layer", "lock", "models", "routing", "target",
    ],
    // Foundation
    &[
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
];

/// Upward imports that were here before the rule: `"from -> to"` to the files that make them.
/// This list only shrinks. An entry whose import is gone fails the check until it is deleted.
const ALLOWED_UPWARD_IMPORTS: &[(&str, &[&str])] = &[
    ("build -> cli", &["src/build/mod.rs", "src/build/view.rs"]),
    (
        "compiler -> build",
        &["src/compiler/mod.rs", "src/compiler/native_agents.rs"],
    ),
    (
        "compiler -> sync",
        &[
            "src/compiler/config_entries/file_hooks.rs",
            "src/compiler/config_entries/mod.rs",
            "src/compiler/config_entries/render.rs",
            "src/compiler/mod.rs",
            "src/compiler/native_agents.rs",
            "src/compiler/skills/kept_loadable.rs",
        ],
    ),
    ("diagnostic -> compiler", &["src/diagnostic.rs"]),
    ("diagnostic -> layer", &["src/diagnostic.rs"]),
    ("diagnostic -> lock", &["src/diagnostic.rs"]),
    ("diagnostic -> models", &["src/diagnostic.rs"]),
    ("diagnostic -> provided", &["src/diagnostic.rs"]),
    ("diagnostic -> resolve", &["src/diagnostic.rs"]),
    ("discover -> compiler", &["src/discover/mod.rs"]),
    ("error -> routing", &["src/error.rs"]),
    ("fs -> sync", &["src/fs/ignore.rs"]),
    ("hash -> lock", &["src/hash/mod.rs"]),
    ("layer -> resolve", &["src/layer.rs"]),
    ("layout -> lock", &["src/layout.rs"]),
    ("local_source -> compiler", &["src/local_source.rs"]),
    ("local_source -> sync", &["src/local_source.rs"]),
    ("lock -> provided", &["src/lock/mod.rs"]),
    ("lock -> resolve", &["src/lock/mod.rs"]),
    ("lock -> sync", &["src/lock/mod.rs", "src/lock/targets.rs"]),
    ("lock -> target_sync", &["src/lock/mod.rs"]),
    ("model -> sync", &["src/model/mod.rs"]),
    ("models -> resolve", &["src/models/dependencies.rs"]),
    ("resolve -> compiler", &["src/resolve/select.rs"]),
    ("staging -> compiler", &["src/staging/publish.rs"]),
    ("target -> target_sync", &["src/target/mod.rs"]),
    (
        "target_sync -> sync",
        &["src/target_sync/classify.rs", "src/target_sync/mod.rs"],
    ),
];

/// Modules in an import cycle inside one layer. A cycle across layers needs an upward import, so
/// the list above already holds those. This list only shrinks, the same way.
const ALLOWED_CYCLE_MEMBERS: &[&str] = &[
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
