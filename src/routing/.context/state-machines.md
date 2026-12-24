# Routing state machines

The index of all machines is [state-machines/index.md](../../../.context/state-machines/index.md).
The evaluator's rules are in [CONTEXT.md](CONTEXT.md).

## Harness routing scan

Which harness candidate the evaluator has accepted for one model (`mod.rs`, `acceptance.rs`). The
state is per candidate, derived on demand from four fields (`installed`, `skip_reason`, `auth`,
`match_evidence`), and the scan is the machine around it. The candidate order is the preferred
harness, then `harness_order` or the default order (Claude, Codex, Pi, OpenCode, agy), then `default_harness`, then all known. Plugin hosting does not block a candidate; permission is target scope and caller exclusions only.

```mermaid
stateDiagram-v2
  [*] --> CandidateQueued: preferred, then harness_order or default order, then default_harness, then all known
  CandidateQueued --> Blocked: permission, not installed, provider constraint, disabled-models, or no match
  CandidateQueued --> Unverified: matched but evidence is passthrough or the auth check is inconclusive
  CandidateQueued --> Eligible: matched with runtime evidence
  Blocked --> CandidateQueued: next candidate
  Unverified --> Selected: kept as the fallback, only if it is the first one
  Unverified --> CandidateQueued: next candidate
  Eligible --> Selected: first eligible wins, the scan stops
  CandidateQueued --> Exhausted: no candidate left and none unverified
  Selected --> [*]: accepted route (eligible or unverified fallback)
  Selected --> Rescanned: not confirmed, and a stale listing was read again
  Exhausted --> Rescanned: a stale listing was read again
  Exhausted --> [*]: nothing stale to read
  Rescanned --> [*]: the second scan's result stands
```

An instance of [an ordered fallback walk](../../../.context/state-machines/fallback-walk.md).

- **A route no listing confirms is scanned once more.** `evaluate_candidates` runs the scan, and if the result is not `Confirmed` or `Constrained`, asks the session to `refresh_stale` the considered harnesses (each at most once per command; off offline, under `--no-refresh-models`, or when the session doesn't allow it). If any listing was read, it scans again and that result stands.
- **Order is preference, never permission.** The candidate list is built from four sources and
  deduped by name, first mention winning, so a harness named both on the command line and in
  `harness_order` keeps the CLI's `RouteSource`.
- **`Eligibility` is computed, not stored.** Four fields must agree and the authoritative rules live in
  `CandidateAssessment::eligibility` (`routing/mod.rs`), while `accept_assessment`,
  `from_routing_trace`, and `listing_issues` consume or mirror those fields and must be checked
  whenever the eligibility rules change.
- **Exhaustion is an empty string, not a state.** On failure `trace.harness` is left `""`. Consumers (`cli/models.rs`,
  `build/policy/harness.rs`) detect exhaustion with `is_empty()`, and `accept_route` on such a
  trace reports `HarnessNotInstalled { harness: "" }`, which is a misleading reason for "no harness
  matched".
- **The unverified fallback is a separate outcome that no consumer distinguishes.** The trace
  looks selected and `match_evidence` came from the fallback.
  `accept_route` then accepts or rejects by `MatchPolicy`, so the same "unknown" trace is accepted
  by one caller and rejected by another.
