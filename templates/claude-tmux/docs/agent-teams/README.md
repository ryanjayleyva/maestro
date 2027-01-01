# Agent Teams Reference (tmux)

Source of truth: https://code.claude.com/docs/en/agent-teams

## Setup (already done by this template)
- `.claude/settings.local.json` sets `CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS=1` and `teammateMode: "tmux"`.

## Prerequisites (per machine, not automated)
1. Install tmux (`brew install tmux` on macOS).
2. Start tmux, then Claude inside it: `tmux` then `claude`.
   (iTerm2 alternative: install the `it2` CLI and enable the Python API; use `tmux -CC`.)
3. Windows: run inside WSL.

## Starting a team
Use natural language and say "agent team" explicitly, e.g.
"Create an agent team with three teammates: one on UX, one on architecture, one as devil's advocate."
Models can be named in the prompt.

## Navigating
- Split-pane mode: switch to a teammate's tmux pane.
- In-process mode: Up/Down select a teammate, Enter opens transcript, Esc clears/interrupts, `x` stops it, Ctrl+T toggles task list.

## Limitations
- One team per session; no nested teams; the lead is fixed.
- Resuming a session does not restore in-process teammates.
- Task status can lag; shutdown can be slow.
- Teammates are not started in non-interactive (`-p`) mode.
- Orphaned tmux sessions named `claude-swarm` may remain if the lead exits; kill with `tmux kill-session -t claude-swarm`.

## Role templates
Add your own team patterns here (reviewers, researchers, implementers per module).
