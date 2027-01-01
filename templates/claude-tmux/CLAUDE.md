# Project Instructions

## Multi-agent orchestration (Claude Code agent teams + tmux)

This project has Claude Code agent teams enabled (see `.claude/settings.local.json`).
For work that parallelizes (independent modules, multi-angle research, review
from several perspectives), propose an agent team before doing it serially.
When spawning, ask for an agent team explicitly, otherwise Claude may use plain subagents.

Full reference, read before spawning a team: @docs/agent-teams/README.md

Rules:
- Teams cost more tokens than one session. Use them only when parallelism pays off.
- Give each teammate its own files/area to avoid edit conflicts.
- One team per session, no nested teams.
