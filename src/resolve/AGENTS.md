# Resolution

Which version of which source is decided in `mars_schema::resolve`, a pure function over answers (`crates/mars-schema/AGENTS.md`); this module builds its request, answers its lookups with git and the disk (`CliAnswers`), and does what the core leaves to the binary on the graph it returns: reports each package's files, finds hooks and items, and selects.

Consumers use `mars_schema::selection`'s result rather than applying filters again. Selection places skill refs and resolution never judges them: its graph lacks the project's own `.mars-src` items and the host's skills, so a ref it cannot place is judged after install by `sync::validate` (a Warning, whoever wrote the Agent) and by `mars_schema::check` for `mars check`. References deferred to a declared provider are judged without host state; sync reports whether the provider is actually available.

`finish` reports each `mars_schema::selection::unmatched_names` entry (`selection.item-missing`: a name in a filter that matches no item of its package) for the project's own entries and the lists of the packages they take whole (a listed item that is gone is one the user does not get): a user-level entry is its own sync's to report, and a host bundle's `exclude` is the host's. It reads the package from that data, not from selection's `diagnostics`, which it does not read: `selection.duplicate-slug` is not reported here, because sync reports the collision when it renames. The warning is held on the dependency's lock row and its items, because the lock records no filter: a sync that only adds or changes a name that installs nothing is not news, and `docs/config/mars-toml.md` (Names that match nothing) tells users to run `mars sync --verbose` after editing a filter.

A later constraint can change an earlier version choice, so resolution restarts. Engine-incompatible versions stay excluded across restarts, and diagnostics must describe the final graph, not a discarded pass. Semver sources can fall back to a compatible version; sources without alternative versions fail.

Keep the authored root distinct from the staged package root: relative dependencies and diagnostics use the authored root. Publication uses `PublishLens`, which excludes local and user configuration so a package is assessed as its consumers see it.

Marketplace entries are untrusted input to git: the schema validates source and ref shapes and the git adapter guards option-like arguments again. Marketplace and plugin content commits have separate lock identities; see [lock ownership](../lock/.context/CONTEXT.md).
