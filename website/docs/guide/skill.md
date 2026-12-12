---
title: Agent skill
description: Install the bundled cc-uax skill for Claude Code, Codex, and compatible agents.
---

# Agent skill

Copy the entire [`skills/cc-uax/`](https://github.com/cyber-tao/cc-uax/tree/master/skills/cc-uax) directory, not only `SKILL.md`. The supporting `agents/` and `references/` content is part of the skill contract.

| Agent | User-level location | Project-level location |
|---|---|---|
| Claude Code | `~/.claude/skills/cc-uax/` | `<repo>/.claude/skills/cc-uax/` |
| Codex | `~/.codex/skills/cc-uax/` | `<repo>/.codex/skills/cc-uax/` |
| Agents-compatible clients | `~/.agents/skills/cc-uax/` | `<repo>/.agents/skills/cc-uax/` |

Prebuilt installers copy the skill into those three user-level locations automatically (and release archives also bundle `skills/cc-uax/` next to the binary). From a source checkout, `bash dev-install.sh` or `.\dev-install.ps1` links the working-tree skill into those user-level locations; see [Install](./install.md).

Ask the agent to:

1. Scan the project first (`cc-uax project`; see [Tutorials](./tutorials.md)).
2. Cite `graphs[].edges`, canonical package paths, and `coverage` / `diagnostics`.
3. Keep `partial`, `unsupported`, and `known_opaque` in the conclusion instead of inventing missing edges.
