---
name: agent
effort: high
models:
  - {model: terra, effort: low}
  - sol
model-policies:
  - {match: {model-glob: 'gpt-*'}, override: {effort: medium}}
---
body
