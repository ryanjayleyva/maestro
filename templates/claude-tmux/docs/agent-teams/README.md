# Agent Teams Reference (tmux)

Source of truth: https://code.claude.com/docs/en/agent-teams

## Must hold
- Start a team only when the user asked for one or agreed to it. Teams cost more tokens than one session.
- One team per session, no nested teams. Give each teammate its own files or area.
- Run the team in its own new tmux window. The team leader validates the work and reports to the main session, which validates it again before calling it done.
- This never overrides the project's other rules.

## Setup
Agent teams need two keys in `.claude/settings.local.json`. maestro adds that file only on the machine where it ran and only if it was absent. The file is per developer, so it may be missing or lack these keys on yours:

```json
{
  "teammateMode": "tmux",
  "env": {
    "CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS": "1"
  }
}
```

- If the file or a key is absent, add it by hand (`env` is an object; keep your other keys). `maestro print claude-tmux .claude/settings.local.json` prints this snippet.
- `teammateMode: "tmux"` is what opens each teammate in its own tmux pane. The prompt does not control that.

## Prerequisites (per machine, not automated)
1. Install tmux (`brew install tmux` on macOS).
2. Start tmux, then Claude inside it: `tmux` then `claude`. (iTerm2 alternative:
   install the `it2` CLI and enable the Python API; use `tmux -CC`.)
3. Windows: run inside WSL.

## Starting a team
Say "agent team" explicitly. Subagents return their results to the caller only,
and Claude may pick them if you do not ask for a team. Teammates in an agent
team can message each other directly.

You can name a model per teammate in the prompt.

### Run the team in its own tmux window
When Claude is started inside tmux, teammate panes open in the tmux window you
are in. Keep your current window for review and for the main session, which does
the final validation, and run the team in a new window so its panes stay out of
yours.

1. Open a new window and start Claude there: `tmux new-window -n team`, then
   `claude`. Or ask the main session to do it.
2. Paste the prompt below into the new window. That session is the team leader,
   and its teammates open as panes in that window.
3. The team leader validates the team's work, then reports to the main session.
4. The main session validates independently: re-run the checks and read the
   diff. Only then is the work done.

The new window is a separate session, not a nested team. The main session can
list running sessions with `ListAgents` to find the name to report to.

Prompt template (paste it into the new window):

```
Create an agent team (not subagents) to <task>.
Teammates: <role> working only in <files or area>,
<role> working only in <files or area>.
You are the team leader: review their work and run the project's checks
before reporting.
Report the validated result, including what was checked and what was not,
to the main session "<main session name>" with SendMessage.
The main session does the final validation. Do not commit or push.
```

Example (names and paths are illustrative):

```
Create an agent team (not subagents) to add a --json flag to the export
command.
Teammates: one implementing it in src/export/, one writing tests in tests/.
You are the team leader: review their work and run the project's checks
before reporting.
Report the validated result, including what was checked and what was not,
to the main session "Export work [a1b2c3]" with SendMessage.
The main session does the final validation. Do not commit or push.
```

### Single window
Without a second window, ask the main session for the team directly. It becomes
the lead, the panes open in its window, and the lead cannot be replaced, so add
a reviewer teammate to challenge the others' work before you validate.

## Navigating
- Split-pane mode: switch to a teammate's tmux pane.
- In-process mode: Up/Down select a teammate, Enter opens transcript, Esc
  clears/interrupts, `x` stops it, Ctrl+T toggles task list.

## Limitations
- One team per session; no nested teams; the lead is fixed.
- Resuming a session does not restore in-process teammates.
- Task status can lag; shutdown can be slow.
- Teammates are not started in non-interactive (`-p`) mode.
- If the lead exits, teammate panes can be left behind. Inside tmux, close them.
  Started outside tmux, they live in a `claude-swarm` session on a separate tmux
  server; check the source page above before killing it, since that ends a live
  team.

## Role templates
Add your own team patterns here. Starting points:
- **Review:** one reviewer per lens (correctness, security, tests), plus a team
  leader who verifies each finding before reporting.
- **Research:** one teammate per angle, plus a teammate who argues against the
  conclusions.
- **Implementation:** one teammate per module, one for tests, plus a team leader
  who runs the checks.
