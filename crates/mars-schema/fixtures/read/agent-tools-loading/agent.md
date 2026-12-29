---
name: a
description: d
tools:
  "*": defer
  read: allow
  edit: load
  bash: defer
  "bash(git push:*)": defer
  "skill(init)": load
  mcp(github): defer
  mcp(github/create_issue): load
  mcp(*/*): load
  mcp__pubmed__search: load
  "mcp__pubmed__search(x)": load
---
Body.
