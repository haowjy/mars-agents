# Launch policy

Model, harness and execution fields resolve independently. A CLI model pin disables model backups; a CLI harness pin restricts every attempt to that harness. Profile, overlay and alias harnesses are ordered preferences, not pins. Never clear a requested model to make a harness work.

Target scope and caller exclusions both restrict candidates; an exclusion cannot widen target permission. Reject excluded candidates before auth probes. Exhaustion is an error, not a reason to substitute an unassessed harness.

Try the list's default, then its backups in order. `ModelList` (`list.rs`) is the one place the list is built, from the profile, the overlay and `[settings] default_model` (the default when nothing else sets one), and `walk` (`walk.rs`) is the one place it is walked: launch, native copies and plugin builds each pass it a one-model evaluator and get the chosen entry plus an assessment per entry. `mars agents` and `mars models prompting` read the same list. Never derive backups from rules, or pick a default, elsewhere. The walk ranks each candidate (`Rank`): it stops at the first of the best rank and a lower rank stands only when none reaches it, `assess_all` evaluates every entry for a view that shows them, and an entry that can't run gives its reason (an alias with no model is skipped, not fatal; only `-m` on it fails). What a candidate kind means is defined in `walk.rs` only: `Unset` (no default) is the harness's pick, so a native copy names no model and a backup does not stand in for it. the evaluator keeps each model's settings and provenance together. `no-fallback` excludes its own entry, not the whole chain. Share native auth observations across attempts.

See [policy contracts](.context/CONTEXT.md) and [routing](../../routing/AGENTS.md).
