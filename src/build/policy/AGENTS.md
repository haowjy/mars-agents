# Launch policy

Model, harness and execution fields resolve independently. A CLI model pin disables model backups; a CLI harness pin restricts every attempt to that harness. Profile, overlay and alias harnesses are ordered preferences, not pins. Never clear a requested model to make a harness work.

Target scope and caller exclusions both restrict candidates; an exclusion cannot widen target permission. Reject excluded candidates before auth probes. Exhaustion is an error, not a reason to substitute an unassessed harness.

Try the list's default, then its backups in order. `ModelList` (`list.rs`) is the one place the list is built, from the profile and the overlay, and every caller reads it: the launch, native copies, plugin builds, `mars agents` and `mars models prompting`. Never derive backups from rules elsewhere. Defer an unverified route until candidates are exhausted, keeping each model's settings and provenance together. `no-fallback` excludes its own entry, not the whole chain. Share native auth observations across attempts.

See [policy contracts](.context/CONTEXT.md) and [routing](../../routing/AGENTS.md).
