---
name: agent
model: opus
model-policies:
  - {match: {alias: opus}, when: review}
  - {match: {alias: sonnet}}
  - {match: {alias: sol}, no-fallback: true}
---
body
