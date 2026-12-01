# CLI

Under `--json`, stdout must contain exactly one JSON document. Shared output helpers send status messages to stderr in JSON mode; a raw `println!` breaks this.

Model commands follow [models](../models/AGENTS.md) and [harness](../harness/AGENTS.md): availability describes the selected route and keeps unknown evidence unknown.

The user docs are files shipped beside the binary (`help_docs.rs` finds them); Mars never writes them. `-h` stays complete without them: the `Docs:` footer is an extra line, and with no docs folder a warning names the page by its path inside the docs. A page reference in a message goes through `mars_schema::diagnostic::doc_ref`, never a URL.
