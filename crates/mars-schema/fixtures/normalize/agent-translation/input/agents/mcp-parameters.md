---
name: mcp-parameters
description: Claude ignores the parentheses, so each entry names the whole tool.
tools: Read, mcp__github__create_issue(repo:x), mcp__github__get_*(repo:x), mcp__slack
disallowedTools: mcp__github__delete_repo(repo:z), mcp__jira__move(repo:a/b)
---
Body.
