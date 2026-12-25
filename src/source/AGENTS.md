# Package sources

Marketplace entries are untrusted input to git: keep the argument validation at the git invocation boundary as well as in the schema. See [resolution](../resolve/AGENTS.md).

A lookup started early (`ls_remote.rs`) may be one nobody wants, so its `git` and `ssh` must never ask the user anything and must end with Mars, even one that is killed. `platform::process::BackgroundGroup` guarantees both; killing only `git` leaves `ssh` or `git-remote-https` running.
