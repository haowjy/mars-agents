---
name: mcp-parameters
description: Claude ignores the parentheses, so each entry names the whole tool.
tools:
  '*': deny
  Read: allow
  mcp(github/create_issue): allow
  mcp(github/get_*): allow
  mcp(slack/*): allow
  mcp(github/delete_repo): deny
  mcp(jira/move): deny
---
Body.
