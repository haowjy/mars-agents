# Launch policy state machines

The index of all machines is [state-machines/index.md](../../../../.context/state-machines/index.md).
The policy layers and their order are in [CONTEXT.md](CONTEXT.md).

## Launch policy

One launch request's model and harness, as two loops: the outer over the agent's model list,
the inner over harnesses. `walk::walk` (`walk.rs`) is the outer loop and the one definition of
what each candidate means; `resolve_policy` (`mod.rs`) gives it an evaluator and then selects.
The candidates are the asked-for `-m` alone; or else, when `--inherited-model` is passed and either
`--inherited-rank above-profile` is passed or the agent declares no default of its own,
`Candidate::Inherited`, then the list's entries in order, then
`Unset` last when the list has no default; or else the default entry (`Unset` first when the list has
none: the harness picks the model) and each backup in order. `resolve_harness`
(`harness.rs`) takes the pinned branch (`HarnessAttempt`) or calls `routing::evaluate_candidates`.
Candidate evaluation and acceptance ordering are in
[harness routing](../../../routing/.context/state-machines.md); this machine decides what to try
and what a failure means.

```mermaid
stateDiagram-v2
  [*] --> candidate: the asked model alone; or Inherited, the entries, then Unset; or Unset or the default, then each backup
  candidate --> skipped_on_request: an on-request entry (never chosen unless asked)
  candidate --> not_reached: an earlier candidate already won
  candidate --> evaluate: next candidate
  evaluate --> unroutable: no_model, no_route, model_disabled, or a harness denial
  evaluate --> eligible: a runnable route (from another lab when cross-family: lab is set)
  evaluate --> same_lab: runnable, but from the spawner's lab under cross-family: lab
  evaluate --> error_asked: the asked model fails to resolve, or the CLI harness pin is rejected
  unroutable --> candidate
  same_lab --> candidate: remember the first same-lab route
  skipped_on_request --> candidate
  eligible --> selected: the walk stops
  candidate --> selected_same_lab: list ended, the remembered same-lab route stands
  candidate --> error_exhausted: list ended, nothing runs
  selected --> [*]
  selected_same_lab --> [*]
  error_asked --> [*]
  error_exhausted --> [*]
```

An instance of [an ordered fallback walk](../../../../.context/state-machines/fallback-walk.md).

- **`no-fallback` excludes its own entry, not the chain.**
- **A CLI model pin disables backups.** A CLI harness pin restricts every attempt to that harness
  and, if target scope excludes it, is an error.
- **Harness verification stays within one model**: an unverified route (inconclusive auth or
  passthrough listing) still runs its model with an `unverified` note rather than swapping to a
  backup model. Only `cross-family: lab` ranks a runnable candidate below an eligible backup.
- **A list entry or inherited candidate that cannot resolve is skipped with `no_model`**; only a model the caller asked
  for (`-m`) fails the launch. Under `below-profile`, an inherited candidate that a reachable
  harness declared by the agent's profile, overlay or `--harness` can't run is also `unroutable`
  (falling back to the agent's list, then `Unset`); under `above-profile` it routes like `-m`. At
  either rank it takes part in the agent's `cross-family` check.
- **An inherited harness is a preference, not a pin.** When routing does not choose it,
  `harness::route_preferred` routes the candidate again on the next layer's harness and warns
  `skipped inherited harness`.
- **Exhaustion is an error.** Nothing is substituted unassessed.
- **A view's `assess_all` changes no transition.** It also evaluates the skipped and not-reached
  entries so the views can show them, but they keep those states: an on-request entry never
  enters the route report, the choice, the fallback or the exhaustion error.
- Nothing persists. The outcome goes into the launch bundle as `routing` and `provenance`.
- `PolicySource` (`mod.rs`) has a `From` impl for the routing layer's `RouteSource`; a new
  `RouteSource` variant needs its arm there. The harness preference keeps its `RouteSource` from
  `harness_preference` to the router, so nothing converts back.

## Effort resolution

`runnable::resolve_routing` resolves the layers' effort request once the harness model is known:
the catalog row of the provider the harness calls (`models::reasoning::catalog_identity` and
`catalog_row`; one join per harness), then `mars_schema::effort::resolve_effort` over the model's levels and the harness's. A
move is a `launch.warning`. The same row goes into the bundle as `routing.catalog_row`, so
consumers price from it and never re-join. A selective native copy takes that effort from the launch's own result; `emit_all` copies and plugin builds do the same in `profile_for_model`, per harness.

A harness with `SlugShape::Bare` (`agy`) takes model and effort as one slug, so `resolve_routing`
takes what `models::slug_tiers::find` found in the listing, which is also the rule routing uses to
confirm the model (a listed slug or a family with listed tiers; a bare prefix such as `gemini-4`
is no match, so the two never disagree). `pick_tier` resolves the
effort over the family's listed tiers (not the harness's static levels) and returns the slug that
carries it. `harness_model` is that slug and `effort` is the tier it carries; no effort sends the
bare family, one tier always runs, and an untiered slug sends no effort. The effort a tiered `-m`
slug carries sits at the precedence of the layer that named the model (`PolicySource::precedence` for the
launch's `InheritedRank`, the order `resolve_policy_field` lists): an effort at that layer or above overrides it, with a warning when
the tier changes; below it, the tier wins with a warning (a default from an alias or the settings loses quietly). A move never fails the launch. With no
usable listing, or no listed slug for the model, the model passes through and an effort is dropped
with a warning that says which.
