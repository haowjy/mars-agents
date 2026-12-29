# Package sources

Marketplace entries are untrusted input to git: keep the argument validation at the git invocation boundary as well as in the schema. See [resolution](../resolve/AGENTS.md).

A lookup started early (`ls_remote.rs`) may be one nobody wants, so its `git` and `ssh` must never ask the user anything and must end with Mars, even one that is killed. `platform::process::BackgroundGroup` guarantees both; killing only `git` leaves `ssh` or `git-remote-https` running.

A git command that contacts a remote goes through `platform::remote_git`, never `run_git`, which would wait for a silent server forever. It fails with `MarsError::RemoteSilent`; do not try another way to get the same thing after that, because each attempt waits out the limit again. Don't put a clock on the whole command or move it to its own process group: the first kills a slow download or a person at a passphrase prompt, the second stops git when it asks for a password. Its own group is right only for a lookup that must not ask (`Login::Never`, early lookups).

Ask GitHub directly only through `github.rs`, for refs and archives alike. `github::repo` decides whether it may be asked at all: a URL the user's git rewrites or sends through a proxy stays with git. `None` from a request means git must answer, and an error means GitHub did not answer in time, which git would wait for again: do not turn one into the other. A listing that is cut short or not understood is `None`, never an empty list, because "no tags" makes Mars install the default branch.
