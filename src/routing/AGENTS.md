# Routing

Models commands and launch bundles share candidate evaluation so they agree on harness selection. Apply target scope and caller exclusions before probing; keep physical installation facts separate from permission.

Support, authentication and selection are separate facts. The preferred harness is tried first in candidate order, and routing defers the first unverified route while looking for an eligible harness for that model; never promote a blocked route. Authentication uncertainty is not rejection, and a successful credential-gated listing doesn't prove quota.

Native compilation assesses support without probing accounts. Runtime consumers use the selected assessment for availability and the launch ID instead of repeating support selection. The route report's wire types live in `mars_schema::launch_bundle`; `src/routing/report.rs` only converts the internal trace and config scope into them. See [routing contracts](.context/CONTEXT.md).
