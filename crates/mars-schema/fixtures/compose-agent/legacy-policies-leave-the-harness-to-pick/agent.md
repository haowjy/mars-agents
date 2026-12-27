---
name: agent
model-policies:
  - {match: {alias: sonnet}, override: {effort: low}, when: drafts}
  - {match: {model: gpt-6}, no-fallback: true}
  - {match: {model-glob: 'claude-*'}, override: {effort: high}}
---
body
