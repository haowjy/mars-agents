---
name: reviewer
description: Reviews pull requests
tools:
  mcp(github): allow
  mcp(github/create_issue(repo:acme*)): deny
  "mcp(github/create_issue( Repo : acme/x:(y) ))": ask
  "mcp__github__merge(a:1, b:2)": deny
  mcp(claude.ai Gmail/send(to:*@acme.com)): ask
  # Each of these would restrict nothing.
  mcp(github/x(repo:a)): allow
  mcp(github/x(repo:b)): load
  mcp(github/x(repo:c)): defer
  mcp__github__x(repo:d): allow
  mcp(github/create_*(repo:x)): deny
  mcp(github(repo:x)): deny
  mcp(github/*(repo:x)): deny
  mcp(*/x(repo:x)): deny
  mcp__github__create_*(repo:x): deny
  mcp__github(repo:x): deny
  mcp(github/x(repo)): deny
  mcp(github/x(:x)): deny
  mcp(github/x(repo:)): deny
  mcp(github/x()): deny
  mcp(github/x(re*o:x)): deny
  mcp(github/x(my repo:x)): deny
  mcp(github/x(repo:x): deny
  mcp(github/x(repo:x)y): deny
  mcp(git(hub)/x): deny
---
Review.
