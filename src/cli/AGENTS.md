# CLI

Under `--json`, stdout must contain exactly one JSON document. Shared output helpers send status messages to stderr in JSON mode; a raw `println!` breaks this.

Model commands follow [models](../models/AGENTS.md) and [harness](../harness/AGENTS.md): availability describes the selected route and keeps unknown evidence unknown.

A help request is the only path that writes the user docs (`help_docs.rs`). It adds a `Docs:` footer to `-h` and nothing else: help text stays complete without the docs, and a failed write never fails `-h`.
