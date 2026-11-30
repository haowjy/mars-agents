# Policy resolution

Harness precedence is CLI, overlay, overlay model policy, profile, profile model policy, settings model policy, then alias. Resolve it independently of model precedence: a CLI model does not erase a profile harness preference. A blocked CLI harness still permits implicit model backups on that harness; a CLI model pin prevents backups.

Keep each model attempt's route, settings and provenance together. If no eligible or supported preferred route wins, select the first whole unverified attempt, not a reconstruction from the last attempt. Append every trace to the aggregate report before moving on; a configuration rejection before assessment is an unassessed attempt, not a fabricated verdict.

`effort`, `sandbox`, `approval` and `network` come from the first layer that sets them: CLI, the overlay's entry or rule for the chosen model, the overlay's own field, the profile's entry or rule, the profile's field, a settings rule, the alias. Each layer's first matching rule is matched on its own, so a rule that leaves a field unset passes it to the layer below. The model list (`list.rs`) fixes order and roles; its entries are also the overlay's and profile's rules for their models, and `PolicySource`'s order is this precedence.
