# MCP tool policy

The schema crate owns canonical MCP reference parsing; `mars_schema::tool_project` projects those references to harness permissions. An unsupported reference produces no native permission and records lossiness, rather than granting broader access. Codex cannot express per-tool MCP permissions through its agent tool list, and Pi drops MCP permissions. Claude's flags take a `*` anywhere in a deny or ask, and in an allow only after a server named in full; its agent files take only one tool or one whole server and ignore the rest without a message, so `tool_loss::claude_file_gap` keeps those rules out of the file and reports them.

`mars_schema::tool_project::project` retains permission-to-tool bindings through conflict resolution. Bundle consumers must use the resulting native permission and tool availability fields separately; deriving one from the other can restore a tool whose permission was removed.

`tools.mcp` in a launch bundle is a legacy list of allowed permission names, not MCP server configuration. `tools.rules` is authoritative for spawn-time tool policy.
