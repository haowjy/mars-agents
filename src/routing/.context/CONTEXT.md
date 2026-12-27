# Routing contracts

Fixed harnesses are assessed without harness fallback (a fixed CLI harness still permits implicit model backups on that same harness); profile and alias harnesses are preferences in the ordered candidate loop. Target permission applies to both. Generic targets and an explicitly empty scope grant no harness permission; only absent target configuration is unrestricted.

Selection kind says how a route was chosen; match evidence says what supports it. Keep those dimensions separate so a fixed choice does not imply confirmed support. Acceptance rejects blocked candidates even if their executable and model are present.

Support and authentication are independent: a successful credential-gated listing (Pi, OpenCode or Antigravity) implies configured authentication, but a failed latest listing does not, even when last-good model evidence remains. Views and native compilation that start no harness command use `NativeAuthCache::assumed()` (`AuthState::Assumed`) so they materialize supported agents without probing accounts.

Serialize `RouteDecisionReport`, not the internal trace: the report is the stable output boundary. Its selected pointer identifies an accepted route, including an earlier deferred attempt; it does not establish that a process ran. Its wire types live in `mars_schema::launch_bundle`; `src/routing/report.rs` converts the internal `RoutingTrace` and config scope into them and holds no copy.
